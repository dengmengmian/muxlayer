//! Bounded domain evidence store and deterministic fake-IP pool.
//!
//! Evidence is recorded with TTLs and optional application scope. A shared IP
//! claimed by multiple domains yields `Ambiguous` instead of a guess; entries
//! scoped to another app are never returned to a different app.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

pub const FAKE_V4_CAPACITY: u32 = 65_534;
pub const FAKE_V6_CAPACITY: u128 = (1 << 18) - 2;
pub const DEFAULT_MAX_FAKE_ENTRIES: usize = 4096;
pub const DEFAULT_MAX_EVIDENCE_ENTRIES: usize = 8192;
pub const DEFAULT_MAX_DOMAINS_PER_IP: usize = 16;
pub const DEFAULT_MAX_IPS_PER_DOMAIN: usize = 32;
pub const MAX_EVIDENCE_TTL_SECONDS: u32 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomainEvidenceSource {
    FlowHostname,
    FakeIp,
    DnsResponse,
    DnsCache,
    Ambiguous,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attribution {
    Known {
        domain: String,
        source: DomainEvidenceSource,
    },
    Ambiguous {
        domains: Vec<String>,
    },
    Unknown,
}

pub fn normalize_domain(domain: &str) -> Option<String> {
    let trimmed = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    if trimmed.parse::<IpAddr>().is_ok() {
        return None;
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return None;
        }
    }
    Some(trimmed)
}

const FAKE_V4_BASE: u32 = 0xC612_0000; // 198.18.0.0
const FAKE_V6_BASE: u128 = 0xfc00_0000_0000_0000_0000_0000_0000_0000;

fn fnv1a64(value: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn slot_ip(slot: u128, ipv6: bool) -> IpAddr {
    if ipv6 {
        IpAddr::V6(Ipv6Addr::from(FAKE_V6_BASE + slot))
    } else {
        IpAddr::V4(Ipv4Addr::from(FAKE_V4_BASE + slot as u32))
    }
}

#[derive(Debug, Clone)]
struct FakeEntry {
    domain: String,
    expires_at_ms: u64,
    seq: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedFakeState {
    version: u32,
    entries: Vec<PersistedFakeEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedFakeEntry {
    domain: String,
    address: String,
    expires_at_ms: u64,
}

pub struct FakeIpPool {
    max_entries: usize,
    entries: HashMap<IpAddr, FakeEntry>,
    by_domain_v4: HashMap<String, IpAddr>,
    by_domain_v6: HashMap<String, IpAddr>,
    next_seq: u64,
}

impl FakeIpPool {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.clamp(1, FAKE_V4_CAPACITY as usize),
            entries: HashMap::new(),
            by_domain_v4: HashMap::new(),
            by_domain_v6: HashMap::new(),
            next_seq: 1,
        }
    }

    fn remove_ip(&mut self, address: IpAddr) {
        if let Some(entry) = self.entries.remove(&address) {
            let map = if address.is_ipv6() {
                &mut self.by_domain_v6
            } else {
                &mut self.by_domain_v4
            };
            if map.get(&entry.domain).copied() == Some(address) {
                map.remove(&entry.domain);
            }
        }
    }

    fn prune(&mut self, now_ms: u64) {
        let expired: Vec<IpAddr> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.expires_at_ms <= now_ms)
            .map(|(address, _)| *address)
            .collect();
        for address in expired {
            self.remove_ip(address);
        }
    }

    fn evict_one(&mut self) -> bool {
        let Some(victim) = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.seq)
            .map(|(address, _)| *address)
        else {
            return false;
        };
        self.remove_ip(victim);
        true
    }

    pub fn allocate(&mut self, domain: &str, ipv6: bool, ttl_seconds: u32, now_ms: u64) -> IpAddr {
        let normalized = normalize_domain(domain).unwrap_or_else(|| "invalid.invalid".to_owned());
        let ttl_ms = u64::from(ttl_seconds.max(1)) * 1000;
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let existing = if ipv6 {
            self.by_domain_v6.get(&normalized).copied()
        } else {
            self.by_domain_v4.get(&normalized).copied()
        };
        if let Some(address) = existing {
            if let Some(entry) = self.entries.get_mut(&address) {
                if entry.expires_at_ms > now_ms {
                    entry.expires_at_ms = expires_at_ms;
                    return address;
                }
            }
            self.remove_ip(address);
        }
        self.prune(now_ms);
        while self.entries.len() >= self.max_entries {
            if !self.evict_one() {
                break;
            }
        }
        let capacity = if ipv6 {
            FAKE_V6_CAPACITY
        } else {
            u128::from(FAKE_V4_CAPACITY)
        };
        let mut slot = u128::from(fnv1a64(&normalized)) % capacity + 1;
        let start = slot;
        loop {
            let address = slot_ip(slot, ipv6);
            if !self.entries.contains_key(&address) {
                let seq = self.next_seq;
                self.next_seq += 1;
                self.entries.insert(
                    address,
                    FakeEntry {
                        domain: normalized.clone(),
                        expires_at_ms,
                        seq,
                    },
                );
                if ipv6 {
                    self.by_domain_v6.insert(normalized, address);
                } else {
                    self.by_domain_v4.insert(normalized, address);
                }
                return address;
            }
            slot = if slot >= capacity { 1 } else { slot + 1 };
            if slot == start {
                // Every slot is occupied; evict the oldest entry and retry.
                if !self.evict_one() {
                    break;
                }
                slot = u128::from(fnv1a64(&normalized)) % capacity + 1;
            }
        }
        // Unreachable for a bounded pool unless capacity is zero; return a
        // deterministic slot address instead of panicking.
        slot_ip(1, ipv6)
    }

    pub fn lookup(&mut self, address: IpAddr, now_ms: u64) -> Option<String> {
        let expired = self
            .entries
            .get(&address)
            .map(|entry| entry.expires_at_ms <= now_ms)
            .unwrap_or(true);
        if expired {
            self.remove_ip(address);
            return None;
        }
        self.entries.get(&address).map(|entry| entry.domain.clone())
    }

    pub fn is_fake_ip(address: IpAddr) -> bool {
        match address {
            IpAddr::V4(v4) => {
                let octets = v4.octets();
                octets[0] == 198 && octets[1] == 18
            }
            IpAddr::V6(v6) => {
                let value = u128::from(v6);
                let mask = u128::MAX << 110;
                (value & mask) == FAKE_V6_BASE
            }
        }
    }

    pub fn len(&mut self, now_ms: u64) -> usize {
        self.prune(now_ms);
        self.entries.len()
    }

    pub fn is_empty(&mut self, now_ms: u64) -> bool {
        self.len(now_ms) == 0
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.by_domain_v4.clear();
        self.by_domain_v6.clear();
    }

    pub fn save_json(&mut self, now_ms: u64) -> String {
        self.prune(now_ms);
        let mut entries: Vec<PersistedFakeEntry> = self
            .entries
            .iter()
            .map(|(address, entry)| PersistedFakeEntry {
                domain: entry.domain.clone(),
                address: address.to_string(),
                expires_at_ms: entry.expires_at_ms,
            })
            .collect();
        entries.sort_by(|left, right| {
            left.domain
                .cmp(&right.domain)
                .then_with(|| left.address.cmp(&right.address))
        });
        serde_json::to_string(&PersistedFakeState {
            version: 1,
            entries,
        })
        .unwrap_or_else(|_| "{\"version\":1,\"entries\":[]}".to_owned())
    }

    pub fn load_json(&mut self, json: &str, now_ms: u64) -> usize {
        self.clear();
        let Ok(state) = serde_json::from_str::<PersistedFakeState>(json) else {
            return 0;
        };
        if state.version != 1 {
            return 0;
        }
        let mut loaded = 0usize;
        for persisted in state.entries {
            if self.entries.len() >= self.max_entries {
                break;
            }
            if persisted.expires_at_ms <= now_ms {
                continue;
            }
            let Some(domain) = normalize_domain(&persisted.domain) else {
                continue;
            };
            let Ok(address) = persisted.address.parse::<IpAddr>() else {
                continue;
            };
            if !Self::is_fake_ip(address) || self.entries.contains_key(&address) {
                continue;
            }
            let map = if address.is_ipv6() {
                &mut self.by_domain_v6
            } else {
                &mut self.by_domain_v4
            };
            if map.contains_key(&domain) {
                continue;
            }
            map.insert(domain.clone(), address);
            let seq = self.next_seq;
            self.next_seq += 1;
            self.entries.insert(
                address,
                FakeEntry {
                    domain,
                    expires_at_ms: persisted.expires_at_ms,
                    seq,
                },
            );
            loaded += 1;
        }
        loaded
    }
}

#[derive(Debug, Clone)]
struct EvidenceEntry {
    domain: String,
    source: DomainEvidenceSource,
    app_scope: Option<String>,
    expires_at_ms: u64,
    seq: u64,
}

#[derive(Debug, Clone)]
struct DomainRecord {
    real_ips: Vec<IpAddr>,
    expires_at_ms: u64,
}

pub struct DomainEvidenceStore {
    max_entries: usize,
    entries: HashMap<IpAddr, Vec<EvidenceEntry>>,
    domains: HashMap<String, DomainRecord>,
    total: usize,
    next_seq: u64,
}

impl DomainEvidenceStore {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.clamp(1, 100_000),
            entries: HashMap::new(),
            domains: HashMap::new(),
            total: 0,
            next_seq: 1,
        }
    }

    fn next_seq(&mut self) -> u64 {
        let value = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        value
    }

    fn prune_expired(&mut self, now_ms: u64) {
        let mut expired_total = 0usize;
        let mut empty_ips = Vec::new();
        for (address, list) in self.entries.iter_mut() {
            let before = list.len();
            list.retain(|entry| entry.expires_at_ms > now_ms);
            expired_total += before.saturating_sub(list.len());
            if list.is_empty() {
                empty_ips.push(*address);
            }
        }
        for address in empty_ips {
            self.entries.remove(&address);
        }
        self.total = self.total.saturating_sub(expired_total);
        self.domains
            .retain(|_, record| record.expires_at_ms > now_ms);
    }

    fn evict_one_oldest(&mut self) -> bool {
        let mut victim: Option<(IpAddr, usize, u64)> = None;
        for (address, list) in self.entries.iter() {
            for (index, entry) in list.iter().enumerate() {
                if victim.map(|(_, _, seq)| entry.seq < seq).unwrap_or(true) {
                    victim = Some((*address, index, entry.seq));
                }
            }
        }
        let Some((address, index, _)) = victim else {
            return false;
        };
        let remove_ip = if let Some(list) = self.entries.get_mut(&address) {
            if index < list.len() {
                list.remove(index);
                self.total = self.total.saturating_sub(1);
            }
            list.is_empty()
        } else {
            false
        };
        if remove_ip {
            self.entries.remove(&address);
        }
        true
    }

    pub fn record(
        &mut self,
        domain: &str,
        real_ips: &[IpAddr],
        source: DomainEvidenceSource,
        ttl_seconds: u32,
        app_scope: Option<&str>,
        now_ms: u64,
    ) {
        let Some(domain) = normalize_domain(domain) else {
            return;
        };
        let ttl = ttl_seconds.clamp(1, MAX_EVIDENCE_TTL_SECONDS);
        let expires_at_ms = now_ms.saturating_add(u64::from(ttl) * 1000);
        let scope = app_scope
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 512)
            .map(str::to_owned);
        self.prune_expired(now_ms);

        let mut unique: Vec<IpAddr> = Vec::new();
        for address in real_ips {
            if !unique.contains(address) {
                unique.push(*address);
                if unique.len() >= DEFAULT_MAX_IPS_PER_DOMAIN {
                    break;
                }
            }
        }
        if !unique.is_empty() {
            self.domains.insert(
                domain.clone(),
                DomainRecord {
                    real_ips: unique.clone(),
                    expires_at_ms,
                },
            );
        }

        for address in unique {
            let seq = self.next_seq();
            let list = self.entries.entry(address).or_default();
            list.retain(|entry| entry.expires_at_ms > now_ms);
            if let Some(existing) = list
                .iter_mut()
                .find(|entry| entry.domain == domain && entry.app_scope == scope)
            {
                existing.source = source;
                existing.expires_at_ms = expires_at_ms;
                existing.seq = seq;
                continue;
            }
            while list.len() >= DEFAULT_MAX_DOMAINS_PER_IP {
                if let Some((index, _)) = list.iter().enumerate().min_by_key(|(_, entry)| entry.seq)
                {
                    list.remove(index);
                    self.total = self.total.saturating_sub(1);
                } else {
                    break;
                }
            }
            list.push(EvidenceEntry {
                domain: domain.clone(),
                source,
                app_scope: scope.clone(),
                expires_at_ms,
                seq,
            });
            self.total += 1;
            while self.total > self.max_entries {
                if !self.evict_one_oldest() {
                    break;
                }
            }
        }
    }

    pub fn lookup(&mut self, ip: IpAddr, app_keys: &[String], now_ms: u64) -> Attribution {
        let mut remove_ip = false;
        let (scoped, shared) = {
            let Some(list) = self.entries.get_mut(&ip) else {
                return Attribution::Unknown;
            };
            let before = list.len();
            list.retain(|entry| entry.expires_at_ms > now_ms);
            self.total = self.total.saturating_sub(before.saturating_sub(list.len()));
            if list.is_empty() {
                remove_ip = true;
                (Vec::new(), Vec::new())
            } else {
                let scoped: Vec<&EvidenceEntry> = list
                    .iter()
                    .filter(|entry| {
                        entry
                            .app_scope
                            .as_ref()
                            .is_some_and(|scope| app_keys.iter().any(|key| key == scope))
                    })
                    .collect();
                let shared: Vec<&EvidenceEntry> = list
                    .iter()
                    .filter(|entry| entry.app_scope.is_none())
                    .collect();
                (scoped, shared)
            }
        };
        if remove_ip {
            self.entries.remove(&ip);
            return Attribution::Unknown;
        }
        // Own-app evidence and shared-resolver evidence are both relevant:
        // when a shared upstream maps one IP to another domain, preferring the
        // scoped entry silently would guess which domain the connection meant.
        if scoped.is_empty() && shared.is_empty() {
            return Attribution::Unknown;
        }
        let mut domains: std::collections::BTreeMap<String, DomainEvidenceSource> =
            std::collections::BTreeMap::new();
        for entry in scoped.iter().chain(shared.iter()) {
            domains
                .entry(entry.domain.clone())
                .and_modify(|source| {
                    *source = entry.source;
                })
                .or_insert(entry.source);
        }
        if domains.len() == 1 {
            let (domain, source) = domains.into_iter().next().expect("one domain");
            Attribution::Known { domain, source }
        } else {
            Attribution::Ambiguous {
                domains: domains.into_keys().collect(),
            }
        }
    }

    pub fn real_ips(&mut self, domain: &str, now_ms: u64) -> Option<(Vec<IpAddr>, u64)> {
        let normalized = normalize_domain(domain)?;
        let record = self.domains.get(&normalized)?;
        if record.expires_at_ms <= now_ms {
            self.domains.remove(&normalized);
            return None;
        }
        let remaining_ms = record.expires_at_ms.saturating_sub(now_ms);
        Some((record.real_ips.clone(), remaining_ms.div_ceil(1000).max(1)))
    }

    pub fn len(&mut self, now_ms: u64) -> usize {
        self.prune_expired(now_ms);
        self.total
    }

    pub fn is_empty(&mut self, now_ms: u64) -> bool {
        self.len(now_ms) == 0
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.domains.clear();
        self.total = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn fnv1a(domain: &str) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in domain.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    #[test]
    fn fake_ip_is_deterministic_distinct_and_family_separated() {
        let mut pool = FakeIpPool::new(64);
        let a = pool.allocate("example-a.test", false, 60, 1_000);
        let a_again = pool.allocate("example-a.test", false, 60, 2_000);
        assert_eq!(a, a_again);
        let b = pool.allocate("example-b.test", false, 60, 1_000);
        assert_ne!(a, b);
        assert!(FakeIpPool::is_fake_ip(a));
        assert!(FakeIpPool::is_fake_ip(b));
        let v6 = pool.allocate("example-a.test", true, 60, 1_000);
        assert!(v6.is_ipv6());
        assert!(FakeIpPool::is_fake_ip(v6));
        assert_ne!(ip("104.20.23.154"), v6);
        assert!(!FakeIpPool::is_fake_ip(ip("104.20.23.154")));
        assert!(!FakeIpPool::is_fake_ip(ip("fe80::1")));
        assert_eq!(pool.len(2_000), 3);
    }

    #[test]
    fn hash_collisions_are_probed_to_unique_addresses() {
        let mut pool = FakeIpPool::new(64);
        let mut seen: HashMap<u64, String> = HashMap::new();
        let mut first = String::new();
        let mut second = String::new();
        for index in 0..100_000u32 {
            let domain = format!("c{index}.test");
            let slot = fnv1a(&domain) % u64::from(FAKE_V4_CAPACITY);
            if let Some(previous) = seen.get(&slot) {
                first = previous.clone();
                second = domain;
                break;
            }
            seen.insert(slot, domain);
        }
        assert!(
            !second.is_empty(),
            "expected a hash collision inside 100k names"
        );
        let a = pool.allocate(&first, false, 60, 10);
        let b = pool.allocate(&second, false, 60, 10);
        assert_ne!(a, b);
        assert_eq!(pool.lookup(a, 10).as_deref(), Some(first.as_str()));
        assert_eq!(pool.lookup(b, 10).as_deref(), Some(second.as_str()));
    }

    #[test]
    fn ttl_expiry_and_lru_eviction_bound_the_pool() {
        let mut pool = FakeIpPool::new(2);
        let first = pool.allocate("one.test", false, 1, 1_000);
        let second = pool.allocate("two.test", false, 60, 1_000);
        assert_eq!(pool.lookup(first, 2_001), None);
        assert!(pool.lookup(second, 2_001).is_some());
        assert_eq!(pool.len(2_001), 1);
        let third = pool.allocate("three.test", false, 60, 3_000);
        let fourth = pool.allocate("four.test", false, 60, 3_000);
        assert_eq!(pool.len(3_000), 2);
        assert!(pool.lookup(third, 3_000).is_some());
        assert!(pool.lookup(fourth, 3_000).is_some());
        assert_eq!(pool.lookup(second, 3_000), None);
    }

    #[test]
    fn fake_ip_state_persists_and_rejects_bad_input() {
        let mut pool = FakeIpPool::new(8);
        let mapped = pool.allocate("persist.test", false, 60, 10_000);
        let mapped_v6 = pool.allocate("persist.test", true, 60, 10_000);
        let json = pool.save_json(10_000);
        let mut restored = FakeIpPool::new(8);
        assert_eq!(restored.load_json(&json, 10_500), 2);
        assert_eq!(
            restored.lookup(mapped, 10_500).as_deref(),
            Some("persist.test")
        );
        assert_eq!(
            restored.lookup(mapped_v6, 10_500).as_deref(),
            Some("persist.test")
        );
        assert_eq!(restored.load_json("not-json", 10_500), 0);
        let mut empty = FakeIpPool::new(8);
        assert_eq!(empty.load_json(&pool.save_json(80_000), 80_000), 0);
        assert_eq!(empty.len(80_000), 0);
    }

    #[test]
    fn evidence_attributes_unambiguous_shared_ambiguous_and_expired() {
        let mut store = DomainEvidenceStore::new(32);
        store.record(
            "unique.test",
            &[ip("10.0.0.1")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_000,
        );
        assert_eq!(
            store.lookup(ip("10.0.0.1"), &[], 2_000),
            Attribution::Known {
                domain: "unique.test".to_owned(),
                source: DomainEvidenceSource::DnsResponse,
            }
        );
        store.record(
            "shared-a.test",
            &[ip("10.0.0.9")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_000,
        );
        store.record(
            "shared-b.test",
            &[ip("10.0.0.9")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_000,
        );
        assert_eq!(
            store.lookup(ip("10.0.0.9"), &[], 2_000),
            Attribution::Ambiguous {
                domains: vec!["shared-a.test".to_owned(), "shared-b.test".to_owned()],
            }
        );
        assert_eq!(
            store.lookup(ip("10.0.0.1"), &[], 70_000),
            Attribution::Unknown
        );
        assert_eq!(
            store.lookup(ip("10.9.9.9"), &[], 2_000),
            Attribution::Unknown
        );
    }

    #[test]
    fn app_scoped_evidence_is_isolated_and_preferred() {
        let mut store = DomainEvidenceStore::new(32);
        store.record(
            "app-a.test",
            &[ip("10.0.0.5")],
            DomainEvidenceSource::DnsResponse,
            60,
            Some("bundle:app.a"),
            1_000,
        );
        store.record(
            "app-b.test",
            &[ip("10.0.0.5")],
            DomainEvidenceSource::DnsResponse,
            60,
            Some("bundle:app.b"),
            1_000,
        );
        let keys_a = vec!["bundle:app.a".to_owned(), "path:/tmp/a".to_owned()];
        let keys_b = vec!["bundle:app.b".to_owned()];
        assert_eq!(
            store.lookup(ip("10.0.0.5"), &keys_a, 2_000),
            Attribution::Known {
                domain: "app-a.test".to_owned(),
                source: DomainEvidenceSource::DnsResponse,
            }
        );
        assert_eq!(
            store.lookup(ip("10.0.0.5"), &keys_b, 2_000),
            Attribution::Known {
                domain: "app-b.test".to_owned(),
                source: DomainEvidenceSource::DnsResponse,
            }
        );
        assert_eq!(
            store.lookup(ip("10.0.0.5"), &["bundle:app.c".to_owned()], 2_000),
            Attribution::Unknown
        );
    }

    #[test]
    fn scoped_and_shared_evidence_on_same_ip_is_ambiguous() {
        let mut store = DomainEvidenceStore::new(32);
        store.record(
            "scoped.test",
            &[ip("10.0.0.6")],
            DomainEvidenceSource::DnsResponse,
            60,
            Some("bundle:app.a"),
            1_000,
        );
        store.record(
            "shared.test",
            &[ip("10.0.0.6")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_000,
        );
        assert_eq!(
            store.lookup(ip("10.0.0.6"), &["bundle:app.a".to_owned()], 2_000),
            Attribution::Ambiguous {
                domains: vec!["scoped.test".to_owned(), "shared.test".to_owned()],
            }
        );
        let mut same = DomainEvidenceStore::new(32);
        same.record(
            "same.test",
            &[ip("10.0.0.7")],
            DomainEvidenceSource::DnsResponse,
            60,
            Some("bundle:app.a"),
            1_000,
        );
        same.record(
            "same.test",
            &[ip("10.0.0.7")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_000,
        );
        assert_eq!(
            same.lookup(ip("10.0.0.7"), &["bundle:app.a".to_owned()], 2_000),
            Attribution::Known {
                domain: "same.test".to_owned(),
                source: DomainEvidenceSource::DnsResponse,
            }
        );
    }

    #[test]
    fn evidence_is_bounded_by_global_and_per_ip_caps() {
        let mut store = DomainEvidenceStore::new(3);
        store.record(
            "a.test",
            &[ip("10.0.0.1")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_000,
        );
        store.record(
            "b.test",
            &[ip("10.0.0.2")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_001,
        );
        store.record(
            "c.test",
            &[ip("10.0.0.3")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_002,
        );
        store.record(
            "d.test",
            &[ip("10.0.0.4")],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
            1_003,
        );
        assert!(store.len(2_000) <= 3);
        assert_eq!(
            store.lookup(ip("10.0.0.1"), &[], 2_000),
            Attribution::Unknown
        );
        assert!(matches!(
            store.lookup(ip("10.0.0.4"), &[], 2_000),
            Attribution::Known { .. }
        ));
        let real = store.real_ips("d.test", 2_000).unwrap();
        assert_eq!(real.0, vec![ip("10.0.0.4")]);
        store.clear();
        assert_eq!(store.len(2_000), 0);
    }

    #[test]
    fn domain_normalization_accepts_plain_hostnames_only() {
        assert_eq!(
            normalize_domain(" Example.COM. ").as_deref(),
            Some("example.com")
        );
        assert_eq!(normalize_domain(""), None);
        assert_eq!(normalize_domain("-bad.test"), None);
        assert_eq!(normalize_domain("a..b"), None);
        assert_eq!(normalize_domain("1.2.3.4"), None);
        assert_eq!(normalize_domain("a b.test"), None);
        assert_eq!(normalize_domain("a.test/path"), None);
    }
}
