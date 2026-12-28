//! DNS runtime: resolution, caching, split DNS, DoH/DoT and IPv4/IPv6
//! policy. Fail-closed behaviour is explicit: an unavailable configured
//! resolver is an error unless the policy allows local fallback.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::config::{DnsConfig, DnsLeakPolicy, DnsRoute, DnsServer, DnsServerProtocol};
use crate::error::{NetworkError, NetworkResult};
use crate::util::now_ms;

const DNS_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_DNS_MESSAGE: usize = 65_535;
const MAX_CACHE_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsLookupResult {
    pub host: String,
    pub addresses: Vec<String>,
    pub source: String,
    pub cached: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsRecordAnswer {
    pub host: String,
    pub rcode: u8,
    pub addresses: Vec<String>,
    pub cname_chain: Vec<String>,
    pub ttl_seconds: u32,
    pub cached: bool,
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemDnsResolvers {
    pub default: Vec<SocketAddr>,
    pub scoped: Vec<ScopedSystemResolver>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedSystemResolver {
    pub domain: String,
    pub servers: Vec<SocketAddr>,
}

struct CacheEntry {
    host: String,
    addresses: Vec<IpAddr>,
    cname_chain: Vec<String>,
    expires_at_ms: u64,
}

#[derive(Debug, Default)]
pub struct DnsStats {
    pub cache_hits: AtomicU64,
    pub cache_misses: AtomicU64,
    pub queries: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CoexistenceDns {
    /// (suffix, servers, interface) for third-party split/search DNS.
    preserved: Vec<(String, Vec<SocketAddr>, Option<String>)>,
    /// Original physical resolver servers used for unqualified/local names.
    fallback: Vec<SocketAddr>,
}

impl CoexistenceDns {
    fn is_empty(&self) -> bool {
        self.preserved.is_empty() && self.fallback.is_empty()
    }
}

pub struct DnsRuntime {
    config: StdMutex<DnsConfig>,
    cache: StdMutex<BTreeMap<String, CacheEntry>>,
    system_cache: StdMutex<Option<(Instant, SystemDnsResolvers)>>,
    coexistence: StdMutex<CoexistenceDns>,
    query_id: AtomicU16,
    pub stats: DnsStats,
}

impl DnsRuntime {
    pub fn new(config: DnsConfig) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            config: StdMutex::new(config),
            cache: StdMutex::new(BTreeMap::new()),
            system_cache: StdMutex::new(None),
            coexistence: StdMutex::new(CoexistenceDns {
                preserved: Vec::new(),
                fallback: Vec::new(),
            }),
            query_id: AtomicU16::new(1),
            stats: DnsStats::default(),
        })
    }

    fn parse_server_list(values: &[String]) -> Vec<SocketAddr> {
        let mut servers = Vec::new();
        for raw in values {
            let trimmed = raw.trim();
            let server = trimmed.parse::<SocketAddr>().ok().or_else(|| {
                trimmed
                    .split('%')
                    .next()
                    .unwrap_or(trimmed)
                    .parse::<IpAddr>()
                    .ok()
                    .map(|address| SocketAddr::new(address, 53))
            });
            let Some(server) = server else {
                continue;
            };
            // MuxLayer's own in-tunnel resolver must never become an
            // external upstream (that would recurse through our own TUN).
            if is_virtual_tun_dns(server.ip()) {
                continue;
            }
            if !servers.contains(&server) {
                servers.push(server);
            }
        }
        servers
    }

    fn captured_system_resolvers(&self) -> SystemDnsResolvers {
        let coexistence = self
            .coexistence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut result = SystemDnsResolvers {
            default: coexistence.fallback.clone(),
            scoped: Vec::new(),
        };
        for (suffix, servers, _interface) in &coexistence.preserved {
            if servers.is_empty() {
                continue;
            }
            if !result.scoped.iter().any(|item| item.domain == *suffix) {
                result.scoped.push(ScopedSystemResolver {
                    domain: suffix.clone(),
                    servers: servers.clone(),
                });
            }
        }
        filter_virtual_resolvers(&mut result);
        result
    }

    fn captured_default_servers(&self) -> Vec<SocketAddr> {
        self.captured_system_resolvers().default
    }

    /// Installs the third-party DNS resolvers preserved by Native TUN
    /// coexistence. Returns true when the setting changed (and the cache was
    /// cleared). Only these resolvers are used for preserved suffixes; public
    /// domains keep following the profile DNS policy.
    pub fn set_coexistence_dns(
        &self,
        preserved: &[crate::network_inventory::PreservedDnsSuffix],
        fallback: &[String],
    ) -> bool {
        let mut next = CoexistenceDns {
            preserved: Vec::new(),
            fallback: Self::parse_server_list(fallback),
        };
        for item in preserved {
            let Some(suffix) = crate::network_inventory::normalize_dns_suffix(&item.suffix) else {
                continue;
            };
            let servers = Self::parse_server_list(&item.servers);
            next.preserved
                .push((suffix, servers, item.interface.clone()));
        }
        next.preserved.sort_by(|left, right| left.0.cmp(&right.0));
        let mut current = self
            .coexistence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // While Native TUN is active, live `scutil --dns` can temporarily
        // list only our virtual resolver (filtered above) or disappear during
        // Wi-Fi/VPN transitions. Never replace a known physical snapshot with
        // an empty one; clear_coexistence_dns() still resets it on TUN stop.
        if next.preserved.is_empty() && next.fallback.is_empty() {
            if current.is_empty() {
                return false;
            }
            next = current.clone();
        } else if next.fallback.is_empty() && !current.fallback.is_empty() {
            next.fallback = current.fallback.clone();
        }
        if *current == next {
            return false;
        }
        *current = next;
        drop(current);
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        true
    }

    /// Removes the coexistence resolver snapshot when Native TUN stops.
    pub fn clear_coexistence_dns(&self) {
        let mut current = self
            .coexistence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let was_empty = current.is_empty();
        *current = CoexistenceDns {
            preserved: Vec::new(),
            fallback: Vec::new(),
        };
        drop(current);
        if was_empty {
            return;
        }
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn has_coexistence_dns(&self) -> bool {
        !self
            .coexistence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    }

    /// Resolved servers for a domain owned by a third-party/LAN resolver.
    /// `Some(empty)` means the domain is protected from public resolution but
    /// no usable resolver was observed (fail closed, never leak to a public
    /// upstream).
    fn preserved_servers_for(&self, host: &str) -> Option<Vec<SocketAddr>> {
        let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if normalized.is_empty() {
            return None;
        }
        let coexistence = self
            .coexistence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if coexistence.is_empty() {
            return None;
        }
        let mut best: Option<&(String, Vec<SocketAddr>, Option<String>)> = None;
        for item in &coexistence.preserved {
            if suffix_matches(&normalized, &item.0)
                && best
                    .map(|current| item.0.len() > current.0.len())
                    .unwrap_or(true)
            {
                best = Some(item);
            }
        }
        if let Some((_, servers, _)) = best {
            return Some(if servers.is_empty() {
                coexistence.fallback.clone()
            } else {
                servers.clone()
            });
        }
        let local_name = !normalized.contains('.')
            || ["lan", "internal", "home", "home.arpa", "arpa"]
                .iter()
                .any(|suffix| suffix_matches(&normalized, suffix));
        if local_name {
            return Some(coexistence.fallback.clone());
        }
        None
    }

    pub fn config(&self) -> DnsConfig {
        self.config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn update_config(&self, config: DnsConfig) {
        *self
            .config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn clear_cache(&self) {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Called on real SystemConfiguration network changes for every takeover
    /// mode: drops cached live resolvers and resolved answers so the next
    /// query follows the new Wi-Fi/VPN/DNS configuration immediately.
    pub fn handle_network_change(&self) {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn cache_len(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Current `IP → domain` hints from the cache, used by the system observer
    /// to attach domain evidence to observed connections.
    pub fn cache_hints(&self) -> BTreeMap<IpAddr, String> {
        let now = now_ms();
        let mut hints = BTreeMap::new();
        let cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for entry in cache.values() {
            if entry.expires_at_ms <= now {
                continue;
            }
            let host = &entry.host;
            for address in &entry.addresses {
                let slot = hints.entry(*address).or_insert_with(|| host.clone());
                if slot != host {
                    // Shared IPs (CDNs, reverse proxies) cannot be attributed to
                    // one hostname; mark ambiguous instead of guessing.
                    slot.clear();
                }
            }
        }
        hints
    }

    pub async fn lookup(&self, host: &str) -> NetworkResult<DnsLookupResult> {
        let started = Instant::now();
        let normalized = normalize_host(host)?;
        let config = self.config();
        if normalized.parse::<IpAddr>().is_ok() {
            return Ok(DnsLookupResult {
                host: normalized.clone(),
                addresses: vec![normalized],
                source: "literal".to_owned(),
                cached: false,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
        // Local hosts overrides are authoritative and never consult cache or
        // upstream servers. Family policy still applies so an IPv6-only host
        // can fail explicitly when IPv6 is disabled.
        if let Some(raw) = config.hosts.get(&normalized) {
            let parsed: Vec<IpAddr> = raw
                .iter()
                .filter_map(|value| value.parse::<IpAddr>().ok())
                .collect();
            let filtered = filter_families(&parsed, &config);
            if filtered.is_empty() {
                return Err(NetworkError::new(
                    "dns_no_addresses",
                    format!("hosts 覆写 {normalized} 没有符合 IPv4/IPv6 策略的地址"),
                ));
            }
            return Ok(DnsLookupResult {
                host: normalized,
                addresses: filtered.iter().map(ToString::to_string).collect(),
                source: "hosts".to_owned(),
                cached: false,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
        if let Some(entry) = self.cache_get(&cache_key(&normalized, 0), &config) {
            let addresses = filter_families(&entry.addresses, &config);
            if !addresses.is_empty() {
                self.stats.cache_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(DnsLookupResult {
                    host: normalized,
                    addresses: addresses.iter().map(ToString::to_string).collect(),
                    source: "cache".to_owned(),
                    cached: true,
                    duration_ms: started.elapsed().as_millis() as u64,
                });
            }
        }
        if let Some(servers) = self.preserved_servers_for(&normalized) {
            let mut addresses: Vec<IpAddr> = Vec::new();
            let mut source = "preserved".to_owned();
            let mut last_error: Option<NetworkError> = None;
            for (qtype, enabled) in [(1u16, config.ipv4), (28u16, config.ipv6)] {
                if !enabled {
                    continue;
                }
                match self
                    .resolve_preserved_record(&config, &normalized, qtype, &servers, false)
                    .await
                {
                    Ok(answer) if answer.rcode == 0 => {
                        source = answer.source;
                        for value in answer.addresses {
                            if let Ok(address) = value.parse::<IpAddr>() {
                                if !addresses.contains(&address) {
                                    addresses.push(address);
                                }
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(error) => last_error = Some(error),
                }
            }
            if addresses.is_empty() {
                if let Some(error) = last_error {
                    return Err(error);
                }
            }
            let filtered = filter_families(&addresses, &config);
            if filtered.is_empty() && (config.ipv4 || config.ipv6) {
                return Err(NetworkError::new(
                    "dns_no_addresses",
                    format!("{normalized} 没有符合 IPv4/IPv6 策略的地址"),
                ));
            }
            return Ok(DnsLookupResult {
                host: normalized,
                addresses: filtered.iter().map(ToString::to_string).collect(),
                source,
                cached: false,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        }
        self.stats.cache_misses.fetch_add(1, Ordering::Relaxed);
        self.stats.queries.fetch_add(1, Ordering::Relaxed);

        let is_local = normalized == "localhost" || normalized.ends_with(".local");
        let (route, server) = if is_local {
            (DnsRoute::System, None)
        } else {
            self.select_route(&config, &normalized)?
        };
        let resolved: (Vec<IpAddr>, u32, String) = match route {
            DnsRoute::System => {
                if is_local {
                    let addresses = system_resolve(&normalized).await?;
                    let filtered = filter_families(&addresses, &config);
                    if filtered.is_empty() {
                        return Err(NetworkError::new(
                            "dns_no_addresses",
                            format!("{normalized} 没有符合 IPv4/IPv6 策略的地址"),
                        ));
                    }
                    (filtered, 60, "system".to_owned())
                } else {
                    self.query_system_lookup(&config, &normalized).await?
                }
            }
            DnsRoute::Direct => {
                // Split rules pin one server; the default direct route tries
                // every configured server in order so one unreachable DoH
                // provider does not fail every uncached lookup.
                let candidates: Vec<&DnsServer> = match server {
                    Some(server) => vec![server],
                    None if config.servers.is_empty() => {
                        if config.leak_policy == DnsLeakPolicy::AllowLocalFallback {
                            let (filtered, _ttl, source) =
                                self.query_system_lookup(&config, &normalized).await?;
                            return Ok(DnsLookupResult {
                                host: normalized,
                                addresses: filtered.iter().map(ToString::to_string).collect(),
                                source: format!("{source}-fallback"),
                                cached: false,
                                duration_ms: started.elapsed().as_millis() as u64,
                            });
                        }
                        return Err(NetworkError::new(
                            "dns_no_server",
                            "DNS 策略为直连解析但未配置 DNS 服务器",
                        ));
                    }
                    None => config.servers.iter().collect(),
                };
                let mut resolved_server = None;
                let mut last_error = None;
                for candidate in candidates {
                    if candidate.via.is_some() {
                        last_error = Some(NetworkError::new(
                            "dns_via_outbound_unsupported",
                            "M1 不支持经代理出口访问 DNS 服务器",
                        ));
                        continue;
                    }
                    match query_server(
                        candidate,
                        &normalized,
                        &config,
                        &self.query_id,
                        &self.captured_default_servers(),
                    )
                    .await
                    {
                        Ok(addresses) => {
                            let filtered = filter_families(&addresses.0, &config);
                            if filtered.is_empty() {
                                last_error = Some(NetworkError::new(
                                    "dns_no_addresses",
                                    format!("{normalized} 没有符合 IPv4/IPv6 策略的地址"),
                                ));
                                continue;
                            }
                            resolved_server = Some((filtered, addresses.1, candidate.name.clone()));
                            break;
                        }
                        Err(error) => last_error = Some(error),
                    }
                }
                let Some((filtered, ttl, server_name)) = resolved_server else {
                    return Err(last_error
                        .unwrap_or_else(|| NetworkError::new("dns_no_server", "DNS 解析失败")));
                };
                (filtered, ttl, format!("dns:{server_name}"))
            }
            DnsRoute::Outbound { .. } => {
                return Err(NetworkError::new(
                    "dns_outbound_route_unsupported",
                    "M1 不支持经代理出口解析 DNS",
                ));
            }
        };
        if config.cache {
            let ttl = resolved.1.max(1).min(config.cache_ttl_seconds.max(1));
            self.cache_put(
                &cache_key(&normalized, 0),
                &normalized,
                resolved.0.clone(),
                Vec::new(),
                ttl,
            );
        }
        Ok(DnsLookupResult {
            host: normalized,
            addresses: resolved.0.iter().map(ToString::to_string).collect(),
            source: resolved.2,
            cached: false,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }

    pub async fn resolve(&self, host: &str) -> NetworkResult<Vec<IpAddr>> {
        let result = self.lookup(host).await?;
        let addresses: Vec<IpAddr> = result
            .addresses
            .iter()
            .filter_map(|value| value.parse::<IpAddr>().ok())
            .collect();
        if addresses.is_empty() {
            return Err(NetworkError::new("dns_no_addresses", "解析结果为空"));
        }
        Ok(addresses)
    }

    fn select_route<'a>(
        &self,
        config: &'a DnsConfig,
        host: &str,
    ) -> NetworkResult<(DnsRoute, Option<&'a DnsServer>)> {
        let mut best: Option<(usize, &str)> = None;
        for rule in &config.split {
            let suffix = rule
                .suffix
                .trim()
                .trim_start_matches('.')
                .trim_end_matches('.')
                .to_ascii_lowercase();
            if suffix.is_empty() {
                continue;
            }
            if (host == suffix || host.ends_with(&format!(".{suffix}")))
                && best.map(|(len, _)| suffix.len() > len).unwrap_or(true)
            {
                best = Some((suffix.len(), rule.server_id.as_str()));
            }
        }
        if let Some((_, server_id)) = best {
            let server = config
                .servers
                .iter()
                .find(|server| server.id == server_id)
                .ok_or_else(|| {
                    NetworkError::new("dns_split_server_missing", "DNS 分流引用的服务器不存在")
                })?;
            return Ok((DnsRoute::Direct, Some(server)));
        }
        match &config.default_route {
            DnsRoute::System => Ok((DnsRoute::System, None)),
            DnsRoute::Direct => Ok((DnsRoute::Direct, None)),
            DnsRoute::Outbound { .. } => Ok((DnsRoute::Outbound { id: String::new() }, None)),
        }
    }

    fn cache_get(&self, key: &str, _config: &DnsConfig) -> Option<CacheEntry> {
        let now = now_ms();
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match cache.get(key) {
            Some(entry) if entry.expires_at_ms > now => Some(CacheEntry {
                host: entry.host.clone(),
                addresses: entry.addresses.clone(),
                cname_chain: entry.cname_chain.clone(),
                expires_at_ms: entry.expires_at_ms,
            }),
            Some(_) => {
                cache.remove(key);
                None
            }
            None => None,
        }
    }

    fn cache_put(
        &self,
        key: &str,
        host: &str,
        addresses: Vec<IpAddr>,
        cname_chain: Vec<String>,
        ttl_seconds: u32,
    ) {
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() >= MAX_CACHE_ENTRIES {
            let now = now_ms();
            cache.retain(|_, entry| entry.expires_at_ms > now);
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
        }
        cache.insert(
            key.to_owned(),
            CacheEntry {
                host: host.to_owned(),
                addresses,
                cname_chain,
                expires_at_ms: now_ms().saturating_add(u64::from(ttl_seconds) * 1000),
            },
        );
    }

    /// True when a domain must be resolved locally even if its routing rule
    /// would select a proxy: hosts overrides, .local/localhost and split-DNS
    /// suffixes stay on the local resolver path.
    pub fn is_local_domain(&self, host: &str) -> bool {
        let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if normalized.is_empty() {
            return false;
        }
        if normalized == "localhost" || normalized.ends_with(".local") {
            return true;
        }
        let config = self.config();
        if config.hosts.contains_key(&normalized) {
            return true;
        }
        if self.preserved_servers_for(&normalized).is_some() {
            return true;
        }
        config.split.iter().any(|rule| {
            let suffix = rule
                .suffix
                .trim()
                .trim_start_matches('.')
                .trim_end_matches('.')
                .to_ascii_lowercase();
            !suffix.is_empty() && suffix_matches(&normalized, &suffix)
        })
    }

    async fn system_resolvers(&self) -> SystemDnsResolvers {
        let cached = {
            let cache = self
                .system_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache
                .as_ref()
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(30))
                .map(|(_, resolvers)| resolvers.clone())
        };
        let live = match cached {
            Some(resolvers) => resolvers,
            None => {
                let loaded = load_system_resolvers().await;
                *self
                    .system_cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some((Instant::now(), loaded.clone()));
                loaded
            }
        };
        merge_system_resolvers(live, self.captured_system_resolvers())
    }

    async fn query_system_record(
        &self,
        host: &str,
        qtype: u16,
        prefer_tcp: bool,
    ) -> NetworkResult<(ParsedResponse, String)> {
        let resolvers = self.system_resolvers().await;
        let servers = select_system_servers(&resolvers, host);
        if servers.is_empty() {
            return Err(NetworkError::new(
                "dns_no_server",
                "系统未返回可用的 DNS 服务器",
            ));
        }
        let mut last_error = None;
        for address in servers {
            let query = encode_query(next_query_id(&self.query_id), host, qtype)?;
            let id = u16::from_be_bytes([query[0], query[1]]);
            match query_addr_detailed(address, &query, id, prefer_tcp).await {
                Ok(response) => return Ok((response, format!("system:{address}"))),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error
            .unwrap_or_else(|| NetworkError::new("dns_resolution_failed", "系统 DNS 解析失败")))
    }

    async fn query_system_lookup(
        &self,
        config: &DnsConfig,
        host: &str,
    ) -> NetworkResult<(Vec<IpAddr>, u32, String)> {
        let mut addresses = Vec::new();
        let mut min_ttl = 60u32;
        let mut source = "system".to_owned();
        let mut last_error = None;
        for (qtype, enabled) in [(1u16, config.ipv4), (28u16, config.ipv6)] {
            if !enabled {
                continue;
            }
            match self.query_system_record(host, qtype, false).await {
                Ok((response, answer_source)) => {
                    source = answer_source;
                    if response.rcode != 0 {
                        last_error = Some(NetworkError::new(
                            "dns_resolution_failed",
                            format!("系统 DNS 返回错误码 {}", response.rcode),
                        ));
                        continue;
                    }
                    min_ttl = min_ttl.min(response.ttl_seconds.max(1));
                    for address in response.addresses {
                        if !addresses.contains(&address) {
                            addresses.push(address);
                        }
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        let filtered = filter_families(&addresses, config);
        if filtered.is_empty() {
            if let Some(error) = last_error {
                return Err(error);
            }
            return Err(NetworkError::new(
                "dns_no_addresses",
                format!("{host} 没有符合 IPv4/IPv6 策略的地址"),
            ));
        }
        Ok((filtered, min_ttl, source))
    }

    /// Resolve one record type with structured rcode/CNAME/TTL, using the
    /// configured policy. A System-route query with an upstream hint (the DNS
    /// server intercepted from the app) queries that upstream directly so the
    /// gateway's own resolution never re-enters the transparent DNS ingress.
    pub async fn resolve_record(
        &self,
        host: &str,
        qtype: u16,
        upstream_hint: Option<SocketAddr>,
        prefer_tcp: bool,
    ) -> NetworkResult<DnsRecordAnswer> {
        let normalized = normalize_host(host)?;
        let config = self.config();
        if qtype != 1 && qtype != 28 {
            return Err(NetworkError::new(
                "dns_qtype_unsupported",
                "结构化解析仅支持 A/AAAA 查询",
            ));
        }
        let family_allowed = match qtype {
            1 => config.ipv4,
            28 => config.ipv6,
            _ => false,
        };
        if let Ok(address) = normalized.parse::<IpAddr>() {
            let addresses = if family_allowed
                && matches!((qtype, address), (1, IpAddr::V4(_)) | (28, IpAddr::V6(_)))
            {
                vec![address]
            } else {
                Vec::new()
            };
            return Ok(DnsRecordAnswer {
                host: normalized,
                rcode: 0,
                addresses: addresses.iter().map(ToString::to_string).collect(),
                cname_chain: Vec::new(),
                ttl_seconds: 60,
                cached: false,
                source: "literal".to_owned(),
            });
        }
        if let Some(raw) = config.hosts.get(&normalized) {
            let parsed: Vec<IpAddr> = raw
                .iter()
                .filter_map(|value| value.parse::<IpAddr>().ok())
                .collect();
            let addresses: Vec<IpAddr> = parsed
                .into_iter()
                .filter(|address| {
                    filter_families(std::slice::from_ref(address), &config).len() == 1
                        && match qtype {
                            1 => address.is_ipv4(),
                            28 => address.is_ipv6(),
                            _ => false,
                        }
                })
                .collect();
            return Ok(DnsRecordAnswer {
                host: normalized,
                rcode: 0,
                addresses: addresses.iter().map(ToString::to_string).collect(),
                cname_chain: Vec::new(),
                ttl_seconds: 300,
                cached: false,
                source: "hosts".to_owned(),
            });
        }
        if normalized == "localhost" || normalized.ends_with(".local") {
            let resolved = system_resolve(&normalized).await?;
            let addresses: Vec<IpAddr> = resolved
                .into_iter()
                .filter(|address| match qtype {
                    1 => address.is_ipv4(),
                    28 => address.is_ipv6(),
                    _ => false,
                })
                .filter(|address| {
                    filter_families(std::slice::from_ref(address), &config).len() == 1
                })
                .collect();
            return Ok(DnsRecordAnswer {
                host: normalized,
                rcode: 0,
                addresses: addresses.iter().map(ToString::to_string).collect(),
                cname_chain: Vec::new(),
                ttl_seconds: 60,
                cached: false,
                source: "system".to_owned(),
            });
        }
        if let Some(servers) = self.preserved_servers_for(&normalized) {
            return self
                .resolve_preserved_record(&config, &normalized, qtype, &servers, prefer_tcp)
                .await;
        }
        let key = cache_key(&normalized, qtype);
        if let Some(entry) = self.cache_get(&key, &config) {
            let remaining = entry.expires_at_ms.saturating_sub(now_ms());
            if remaining > 0 {
                self.stats.cache_hits.fetch_add(1, Ordering::Relaxed);
                let addresses: Vec<String> = entry
                    .addresses
                    .into_iter()
                    .filter(|address| match qtype {
                        1 => address.is_ipv4(),
                        28 => address.is_ipv6(),
                        _ => false,
                    })
                    .filter(|address| {
                        filter_families(std::slice::from_ref(address), &config).len() == 1
                    })
                    .map(|address| address.to_string())
                    .collect();
                return Ok(DnsRecordAnswer {
                    host: normalized.clone(),
                    rcode: 0,
                    addresses,
                    cname_chain: entry.cname_chain,
                    ttl_seconds: (remaining.div_ceil(1000)).max(1) as u32,
                    cached: true,
                    source: "cache".to_owned(),
                });
            }
        }
        self.stats.cache_misses.fetch_add(1, Ordering::Relaxed);
        self.stats.queries.fetch_add(1, Ordering::Relaxed);
        let (route, server) = self.select_route(&config, &normalized)?;
        let mut resolved: Option<(ParsedResponse, String)> = None;
        let mut last_error: Option<NetworkError> = None;
        if family_allowed {
            match route {
                DnsRoute::System => {
                    if let Some(hint) = upstream_hint {
                        let query =
                            encode_query(next_query_id(&self.query_id), &normalized, qtype)?;
                        let id = u16::from_be_bytes([query[0], query[1]]);
                        match query_addr_detailed(hint, &query, id, prefer_tcp).await {
                            Ok(response) => {
                                resolved = Some((response, "system-upstream".to_owned()))
                            }
                            Err(error) => last_error = Some(error),
                        }
                    } else {
                        match self
                            .query_system_record(&normalized, qtype, prefer_tcp)
                            .await
                        {
                            Ok((response, source)) => resolved = Some((response, source)),
                            Err(error) => last_error = Some(error),
                        }
                    }
                }
                DnsRoute::Direct => {
                    let candidates: Vec<&DnsServer> = match server {
                        Some(server) => vec![server],
                        None => config.servers.iter().collect(),
                    };
                    if candidates.is_empty() {
                        if config.leak_policy == DnsLeakPolicy::AllowLocalFallback {
                            match self
                                .query_system_record(&normalized, qtype, prefer_tcp)
                                .await
                            {
                                Ok((parsed, _source)) => {
                                    resolved = Some((parsed, "system-fallback".to_owned()));
                                }
                                Err(error) => last_error = Some(error),
                            }
                        } else {
                            return Err(NetworkError::new(
                                "dns_no_server",
                                "DNS 策略为直连解析但未配置 DNS 服务器",
                            ));
                        }
                    } else {
                        for candidate in candidates {
                            if candidate.via.is_some() {
                                last_error = Some(NetworkError::new(
                                    "dns_via_outbound_unsupported",
                                    "M1 不支持经代理出口访问 DNS 服务器",
                                ));
                                continue;
                            }
                            match query_server_record(
                                candidate,
                                &normalized,
                                qtype,
                                &self.query_id,
                                &self.captured_default_servers(),
                            )
                            .await
                            {
                                Ok(response) => {
                                    let rcode = response.rcode;
                                    let has_addresses = !response.addresses.is_empty();
                                    if rcode == 3 || rcode == 0 {
                                        resolved =
                                            Some((response, format!("dns:{}", candidate.name)));
                                        if rcode == 3 || has_addresses {
                                            break;
                                        }
                                    } else {
                                        last_error = Some(NetworkError::with_detail(
                                            "dns_resolution_failed",
                                            format!("DNS 服务器返回错误码 {rcode}"),
                                            candidate.name.clone(),
                                        ));
                                    }
                                }
                                Err(error) => last_error = Some(error),
                            }
                        }
                    }
                }
                DnsRoute::Outbound { .. } => {
                    return Err(NetworkError::new(
                        "dns_outbound_route_unsupported",
                        "M1 不支持经代理出口解析 DNS",
                    ));
                }
            }
        }
        let Some((response, source)) = resolved else {
            if !family_allowed {
                return Ok(DnsRecordAnswer {
                    host: normalized,
                    rcode: 0,
                    addresses: Vec::new(),
                    cname_chain: Vec::new(),
                    ttl_seconds: 60,
                    cached: false,
                    source: "family-disabled".to_owned(),
                });
            }
            return Err(last_error.unwrap_or_else(|| {
                NetworkError::new("dns_no_addresses", format!("{normalized} 解析结果为空"))
            }));
        };
        if response.rcode != 0 {
            return Ok(DnsRecordAnswer {
                host: normalized,
                rcode: response.rcode,
                addresses: Vec::new(),
                cname_chain: Vec::new(),
                ttl_seconds: 60,
                cached: false,
                source,
            });
        }
        let filtered = filter_families(&response.addresses, &config);
        let addresses: Vec<IpAddr> = filtered
            .into_iter()
            .filter(|address| match qtype {
                1 => address.is_ipv4(),
                28 => address.is_ipv6(),
                _ => false,
            })
            .collect();
        let ttl = response
            .ttl_seconds
            .max(1)
            .min(config.cache_ttl_seconds.max(1));
        if config.cache && !addresses.is_empty() {
            self.cache_put(
                &key,
                &normalized,
                addresses.clone(),
                response.cname_chain.clone(),
                ttl,
            );
        }
        Ok(DnsRecordAnswer {
            host: normalized,
            rcode: 0,
            addresses: addresses.iter().map(ToString::to_string).collect(),
            cname_chain: response.cname_chain,
            ttl_seconds: ttl,
            cached: false,
            source,
        })
    }

    async fn resolve_preserved_record(
        &self,
        config: &DnsConfig,
        normalized: &str,
        qtype: u16,
        servers: &[SocketAddr],
        prefer_tcp: bool,
    ) -> NetworkResult<DnsRecordAnswer> {
        if servers.is_empty() {
            return Err(NetworkError::new(
                "dns_preserved_resolver_unavailable",
                format!("{normalized} 属于保留的第三方/局域网域名，但没有可用解析器"),
            ));
        }
        let key = cache_key(normalized, qtype);
        if let Some(entry) = self.cache_get(&key, config) {
            let remaining = entry.expires_at_ms.saturating_sub(now_ms());
            if remaining > 0 {
                self.stats.cache_hits.fetch_add(1, Ordering::Relaxed);
                let addresses: Vec<String> = entry
                    .addresses
                    .into_iter()
                    .filter(|address| match qtype {
                        1 => address.is_ipv4(),
                        28 => address.is_ipv6(),
                        _ => false,
                    })
                    .map(|address| address.to_string())
                    .collect();
                return Ok(DnsRecordAnswer {
                    host: normalized.to_owned(),
                    rcode: 0,
                    addresses,
                    cname_chain: entry.cname_chain,
                    ttl_seconds: (remaining.div_ceil(1000)).max(1) as u32,
                    cached: true,
                    source: "preserved-cache".to_owned(),
                });
            }
        }
        self.stats.cache_misses.fetch_add(1, Ordering::Relaxed);
        self.stats.queries.fetch_add(1, Ordering::Relaxed);
        let mut resolved: Option<(ParsedResponse, String)> = None;
        let mut last_error: Option<NetworkError> = None;
        for address in servers {
            let query = encode_query(next_query_id(&self.query_id), normalized, qtype)?;
            let id = u16::from_be_bytes([query[0], query[1]]);
            match query_addr_detailed(*address, &query, id, prefer_tcp).await {
                Ok(response) => {
                    resolved = Some((response, format!("preserved:{address}")));
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let Some((response, source)) = resolved else {
            return Err(last_error.unwrap_or_else(|| {
                NetworkError::new("dns_preserved_resolver_unavailable", "保留解析器不可用")
            }));
        };
        if response.rcode != 0 {
            return Ok(DnsRecordAnswer {
                host: normalized.to_owned(),
                rcode: response.rcode,
                addresses: Vec::new(),
                cname_chain: Vec::new(),
                ttl_seconds: 60,
                cached: false,
                source,
            });
        }
        let addresses: Vec<IpAddr> = filter_families(&response.addresses, config)
            .into_iter()
            .filter(|address| match qtype {
                1 => address.is_ipv4(),
                28 => address.is_ipv6(),
                _ => false,
            })
            .collect();
        let ttl = response
            .ttl_seconds
            .max(1)
            .min(config.cache_ttl_seconds.max(1));
        if config.cache && !addresses.is_empty() {
            self.cache_put(
                &key,
                normalized,
                addresses.clone(),
                response.cname_chain.clone(),
                ttl,
            );
        }
        Ok(DnsRecordAnswer {
            host: normalized.to_owned(),
            rcode: 0,
            addresses: addresses.iter().map(ToString::to_string).collect(),
            cname_chain: response.cname_chain,
            ttl_seconds: ttl,
            cached: false,
            source,
        })
    }

    /// Forward an arbitrary DNS query (for record types the gateway does not
    /// synthesize) to the configured/original upstream and validate the answer
    /// before it is returned to the app.
    pub async fn forward_raw(
        &self,
        query_bytes: &[u8],
        host: &str,
        upstream_hint: Option<SocketAddr>,
        prefer_tcp: bool,
    ) -> NetworkResult<Vec<u8>> {
        let question = meshvia_gateway::dns_wire::parse_query(query_bytes)
            .map_err(|_| NetworkError::new("dns_protocol_error", "DNS 查询报文无效"))?;
        let config = self.config();
        let normalized = normalize_host(host).unwrap_or_else(|_| question.qname.clone());
        if let Some(servers) = self.preserved_servers_for(&normalized) {
            if servers.is_empty() {
                return Err(NetworkError::new(
                    "dns_preserved_resolver_unavailable",
                    format!("{normalized} 属于保留的第三方/局域网域名，但没有可用解析器"),
                ));
            }
            let mut last_error: Option<NetworkError> = None;
            for address in servers {
                match raw_exchange_addr(address, query_bytes, &question, prefer_tcp).await {
                    Ok(response) => return Ok(response),
                    Err(error) => last_error = Some(error),
                }
            }
            return Err(last_error.unwrap_or_else(|| {
                NetworkError::new("dns_resolution_failed", "保留解析器查询失败")
            }));
        }
        let (route, server) = self.select_route(&config, &normalized)?;
        let id = question.id;
        let mut last_error: Option<NetworkError> = None;
        match route {
            DnsRoute::System => {
                if let Some(hint) = upstream_hint {
                    match raw_exchange_addr(hint, query_bytes, &question, prefer_tcp).await {
                        Ok(response) => return Ok(response),
                        Err(error) => last_error = Some(error),
                    }
                } else {
                    let resolvers = self.system_resolvers().await;
                    let servers = select_system_servers(&resolvers, &normalized);
                    if servers.is_empty() {
                        return Err(NetworkError::new(
                            "dns_no_server",
                            "系统未返回可用的 DNS 服务器",
                        ));
                    }
                    for address in servers {
                        match raw_exchange_addr(address, query_bytes, &question, prefer_tcp).await {
                            Ok(response) => return Ok(response),
                            Err(error) => last_error = Some(error),
                        }
                    }
                }
            }
            DnsRoute::Direct => {
                let candidates: Vec<&DnsServer> = match server {
                    Some(server) => vec![server],
                    None => config.servers.iter().collect(),
                };
                if candidates.is_empty() {
                    if config.leak_policy == DnsLeakPolicy::AllowLocalFallback {
                        let resolvers = self.system_resolvers().await;
                        let servers = select_system_servers(&resolvers, &normalized);
                        if servers.is_empty() {
                            return Err(NetworkError::new(
                                "dns_no_server",
                                "系统未返回可用的 DNS 服务器",
                            ));
                        }
                        for address in servers {
                            match raw_exchange_addr(address, query_bytes, &question, prefer_tcp)
                                .await
                            {
                                Ok(response) => return Ok(response),
                                Err(error) => last_error = Some(error),
                            }
                        }
                    } else {
                        return Err(NetworkError::new(
                            "dns_no_server",
                            "DNS 策略为直连解析但未配置 DNS 服务器",
                        ));
                    }
                } else {
                    for candidate in candidates {
                        if candidate.via.is_some() {
                            last_error = Some(NetworkError::new(
                                "dns_via_outbound_unsupported",
                                "M1 不支持经代理出口访问 DNS 服务器",
                            ));
                            continue;
                        }
                        match raw_exchange_server(
                            candidate,
                            query_bytes,
                            &question,
                            &self.captured_default_servers(),
                        )
                        .await
                        {
                            Ok(response) => return Ok(response),
                            Err(error) => last_error = Some(error),
                        }
                    }
                }
            }
            DnsRoute::Outbound { .. } => {
                return Err(NetworkError::new(
                    "dns_outbound_route_unsupported",
                    "M1 不支持经代理出口解析 DNS",
                ));
            }
        }
        let _ = id;
        Err(last_error
            .unwrap_or_else(|| NetworkError::new("dns_resolution_failed", "DNS 转发失败")))
    }
}

fn normalize_host(host: &str) -> NetworkResult<String> {
    let trimmed = host.trim().trim_end_matches('.');
    if trimmed.is_empty()
        || trimmed.len() > 253
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
        || trimmed.contains('/')
    {
        return Err(NetworkError::new("dns_host_invalid", "域名格式无效"));
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return Ok(trimmed[1..trimmed.len() - 1].to_owned());
    }
    if let Ok(address) = trimmed.parse::<IpAddr>() {
        return Ok(address.to_string());
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn filter_families(addresses: &[IpAddr], config: &DnsConfig) -> Vec<IpAddr> {
    let mut seen = std::collections::BTreeSet::new();
    addresses
        .iter()
        .copied()
        .filter(|address| match address {
            IpAddr::V4(_) => config.ipv4,
            IpAddr::V6(_) => config.ipv6,
        })
        .filter(|address| seen.insert(*address))
        .collect()
}

async fn system_resolve(host: &str) -> NetworkResult<Vec<IpAddr>> {
    let result = tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, 0u16))).await;
    match result {
        Ok(Ok(addresses)) => {
            let mut seen = std::collections::BTreeSet::new();
            let mut out = Vec::new();
            for address in addresses {
                if seen.insert(address.ip()) {
                    out.push(address.ip());
                }
            }
            if out.is_empty() {
                return Err(NetworkError::new(
                    "dns_resolution_failed",
                    format!("{host} 未解析到任何地址"),
                ));
            }
            Ok(out)
        }
        Ok(Err(error)) => Err(NetworkError::with_detail(
            "dns_resolution_failed",
            format!("解析 {host} 失败"),
            error.to_string(),
        )),
        Err(_) => Err(NetworkError::new(
            "dns_timeout",
            format!("解析 {host} 超时"),
        )),
    }
}

fn next_query_id(counter: &AtomicU16) -> u16 {
    let value = counter.fetch_add(1, Ordering::Relaxed);
    if value == 0 {
        counter.fetch_add(1, Ordering::Relaxed)
    } else {
        value
    }
}

/// Query a configured server for the enabled address families, returning
/// addresses and the minimum TTL in seconds.
async fn query_server(
    server: &DnsServer,
    host: &str,
    config: &DnsConfig,
    query_id: &AtomicU16,
    fallback: &[SocketAddr],
) -> NetworkResult<(Vec<IpAddr>, u32)> {
    let mut types = Vec::new();
    if config.ipv4 {
        types.push(1u16);
    }
    if config.ipv6 {
        types.push(28u16);
    }
    let mut addresses: Vec<IpAddr> = Vec::new();
    let mut min_ttl: u32 = 60;
    let mut last_error: Option<NetworkError> = None;
    for qtype in types {
        let id = next_query_id(query_id);
        let query = encode_query(id, host, qtype)?;
        let result = match server.protocol {
            DnsServerProtocol::Udp => query_udp_tcp(server, &query, id, false, fallback).await,
            DnsServerProtocol::Tcp => query_udp_tcp(server, &query, id, true, fallback).await,
            DnsServerProtocol::Dot => query_dot(server, &query, id, fallback).await,
            DnsServerProtocol::Doh => query_doh(server, &query, id, fallback).await,
        };
        match result {
            Ok(response) => {
                if response.rcode != 0 {
                    last_error = Some(NetworkError::with_detail(
                        "dns_resolution_failed",
                        format!("DNS 服务器返回错误码 {}", response.rcode),
                        server.name.clone(),
                    ));
                    continue;
                }
                addresses.extend(response.addresses);
                min_ttl = min_ttl.min(response.ttl_seconds.max(1));
            }
            Err(error) => last_error = Some(error),
        }
    }
    if addresses.is_empty() {
        return Err(last_error.unwrap_or_else(|| {
            NetworkError::new("dns_no_addresses", format!("{host} 解析结果为空"))
        }));
    }
    Ok((addresses, min_ttl))
}

struct ParsedResponse {
    addresses: Vec<IpAddr>,
    ttl_seconds: u32,
    rcode: u8,
    cname_chain: Vec<String>,
}

fn parse_server_host_port(server: &DnsServer) -> NetworkResult<(String, u16)> {
    let default_port = match server.protocol {
        DnsServerProtocol::Dot => 853,
        _ => 53,
    };
    let raw = server.address.trim();
    if raw.is_empty() {
        return Err(NetworkError::new(
            "dns_server_invalid",
            "DNS 服务器地址为空",
        ));
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let (host, tail) = raw_host_port(rest, default_port)?;
        return Ok((format!("[{host}]"), tail));
    }
    raw_host_port(raw, default_port)
}

fn raw_host_port(raw: &str, default_port: u16) -> NetworkResult<(String, u16)> {
    if let Some(rest) = raw.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| NetworkError::new("dns_server_invalid", "IPv6 服务器地址无效"))?;
        let port = match tail.strip_prefix(':') {
            Some(port) => port
                .parse::<u16>()
                .map_err(|_| NetworkError::new("dns_server_invalid", "DNS 端口无效"))?,
            None => default_port,
        };
        return Ok((format!("[{host}]"), port));
    }
    if raw.matches(':').count() == 1 {
        if let Some((host, port)) = raw.rsplit_once(':') {
            if let Ok(port) = port.parse::<u16>() {
                return Ok((host.to_owned(), port));
            }
        }
    }
    Ok((raw.to_owned(), default_port))
}

async fn resolve_server_socket(
    server: &DnsServer,
    fallback: &[SocketAddr],
) -> NetworkResult<SocketAddr> {
    let (host, port) = parse_server_host_port(server)?;
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    if let Ok(ip) = bare.parse::<IpAddr>() {
        let address = SocketAddr::new(ip, port);
        reject_virtual_upstream(address)?;
        return Ok(address);
    }
    // DNS server hostnames must be resolved without re-entering the gateway
    // DNS ingress (mDNSResponder -> transparent proxy -> DNS ingress -> ...).
    let addresses = resolve_host_loop_safe(&bare, fallback).await?;
    let resolved = addresses
        .into_iter()
        .find(|ip| !is_virtual_tun_dns(*ip))
        .map(|ip| SocketAddr::new(ip, port));
    let address =
        resolved.ok_or_else(|| NetworkError::new("dns_server_invalid", "DNS 服务器地址无结果"))?;
    reject_virtual_upstream(address)?;
    Ok(address)
}

async fn resolve_host_loop_safe(host: &str, fallback: &[SocketAddr]) -> NetworkResult<Vec<IpAddr>> {
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if bare.eq_ignore_ascii_case("localhost") {
        return Ok(vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]);
    }
    // Prefer the captured physical snapshot when Native TUN supplied one;
    // then append live system resolvers not already present. This keeps DoH /
    // DoT bootstrap resolution loop-safe even when live scutil is polluted.
    let mut servers: Vec<SocketAddr> = fallback
        .iter()
        .copied()
        .filter(|address| !is_virtual_tun_dns(address.ip()))
        .collect();
    let resolvers = load_system_resolvers().await;
    let mut live = select_system_servers(&resolvers, &bare);
    if live.is_empty() {
        live = resolvers.default;
    }
    for address in live {
        if !is_virtual_tun_dns(address.ip()) && !servers.contains(&address) {
            servers.push(address);
        }
    }
    if servers.is_empty() {
        return Err(NetworkError::new(
            "dns_no_server",
            "无法解析 DNS 服务器主机名：系统没有可用 DNS 服务器",
        ));
    }
    let counter = AtomicU16::new(1);
    let mut last_error: Option<NetworkError> = None;
    for qtype in [1u16, 28u16] {
        for server in &servers {
            let id = next_query_id(&counter);
            let query = encode_query(id, &bare, qtype)?;
            match query_addr_detailed(*server, &query, id, false).await {
                Ok(response) if response.rcode == 0 => {
                    if !response.addresses.is_empty() {
                        let usable: Vec<IpAddr> = response
                            .addresses
                            .into_iter()
                            .filter(|address| !is_virtual_tun_dns(*address))
                            .collect();
                        if !usable.is_empty() {
                            return Ok(usable);
                        }
                    }
                }
                Ok(response) => {
                    last_error = Some(NetworkError::new(
                        "dns_resolution_failed",
                        format!("DNS 服务器主机名解析返回错误码 {}", response.rcode),
                    ));
                }
                Err(error) => last_error = Some(error),
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        NetworkError::new(
            "dns_resolution_failed",
            format!("无法解析 DNS 服务器主机名 {bare}"),
        )
    }))
}

async fn build_doh_client(
    server: &DnsServer,
    fallback: &[SocketAddr],
) -> NetworkResult<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(DNS_TIMEOUT)
        .connect_timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::limited(3))
        .user_agent("MuxLayer-Network/2.0");
    #[cfg(test)]
    for der in test_tls_roots() {
        if let Ok(certificate) = reqwest::Certificate::from_der(&der) {
            builder = builder.add_root_certificate(certificate);
        }
    }
    if let Ok(url) = reqwest::Url::parse(server.address.trim()) {
        if let Some(host) = url.host_str() {
            let bare = host.trim_start_matches('[').trim_end_matches(']');
            let port = url.port_or_known_default().unwrap_or(443);
            if let Ok(ip) = bare.parse::<IpAddr>() {
                reject_virtual_upstream(SocketAddr::new(ip, port))?;
            } else {
                let addresses = resolve_host_loop_safe(bare, fallback).await?;
                let Some(ip) = addresses.into_iter().next() else {
                    return Err(NetworkError::new(
                        "dns_server_invalid",
                        "DoH 服务器主机名没有可用解析地址",
                    ));
                };
                reject_virtual_upstream(SocketAddr::new(ip, port))?;
                builder = builder.resolve(bare, SocketAddr::new(ip, port));
            }
        }
    }
    builder.build().map_err(|error| {
        NetworkError::with_detail(
            "dns_client_failed",
            "初始化 DoH 客户端失败",
            error.to_string(),
        )
    })
}

async fn query_udp_tcp(
    server: &DnsServer,
    query: &[u8],
    expected_id: u16,
    tcp: bool,
    fallback: &[SocketAddr],
) -> NetworkResult<ParsedResponse> {
    let address = resolve_server_socket(server, fallback).await?;
    if tcp {
        return query_tcp_at(address, query, expected_id).await;
    }
    let bind = if address.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0u16; 8], 0))
    };
    let socket = meshvia_connect::platform::bind_udp(bind)
        .await
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "绑定 DNS UDP 套接字失败", error.to_string())
        })?;
    socket.send_to(query, address).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "发送 DNS 查询失败", error.to_string())
    })?;
    let mut buffer = vec![0u8; 4096];
    let (read, _) = tokio::time::timeout(DNS_TIMEOUT, socket.recv_from(&mut buffer))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", format!("DNS 查询超时（{}）", server.name)))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS 响应失败", error.to_string())
        })?;
    let parsed = parse_response(&buffer[..read], expected_id)?;
    if parsed.truncated {
        return query_tcp_at(address, query, expected_id).await;
    }
    Ok(ParsedResponse {
        addresses: parsed.addresses,
        ttl_seconds: parsed.ttl_seconds,
        rcode: parsed.rcode,
        cname_chain: parsed.cname_chain,
    })
}

async fn query_tcp_at(
    address: SocketAddr,
    query: &[u8],
    expected_id: u16,
) -> NetworkResult<ParsedResponse> {
    let mut stream = tokio::time::timeout(
        DNS_TIMEOUT,
        meshvia_connect::platform::connect_tcp_addr(address),
    )
    .await
    .map_err(|_| NetworkError::new("dns_timeout", "连接 DNS TCP 服务器超时"))?
    .map_err(|error| {
        NetworkError::with_detail("dns_io_error", "连接 DNS TCP 服务器失败", error.to_string())
    })?;
    let length = (query.len() as u16).to_be_bytes();
    stream.write_all(&length).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DNS TCP 长度失败", error.to_string())
    })?;
    stream.write_all(query).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DNS TCP 查询失败", error.to_string())
    })?;
    let mut len_buf = [0u8; 2];
    tokio::time::timeout(DNS_TIMEOUT, stream.read_exact(&mut len_buf))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DNS TCP 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS TCP 长度失败", error.to_string())
        })?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length == 0 || length > MAX_DNS_MESSAGE {
        return Err(NetworkError::new(
            "dns_protocol_error",
            "DNS TCP 响应长度无效",
        ));
    }
    let mut response = vec![0u8; length];
    tokio::time::timeout(DNS_TIMEOUT, stream.read_exact(&mut response))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DNS TCP 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS TCP 响应失败", error.to_string())
        })?;
    let parsed = parse_response(&response, expected_id)?;
    Ok(ParsedResponse {
        addresses: parsed.addresses,
        ttl_seconds: parsed.ttl_seconds,
        rcode: parsed.rcode,
        cname_chain: parsed.cname_chain,
    })
}

pub(crate) fn dot_tls_config() -> Arc<rustls::ClientConfig> {
    #[cfg(not(test))]
    {
        static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
        CONFIG
            .get_or_init(|| build_dot_tls_config(Vec::new()))
            .clone()
    }
    #[cfg(test)]
    {
        build_dot_tls_config(test_tls_roots())
    }
}

fn build_dot_tls_config(extra_roots: Vec<Vec<u8>>) -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for certificate in native.certs {
        let _ = roots.add(certificate);
    }
    for der in extra_roots {
        let _ = roots.add(rustls::pki_types::CertificateDer::from(der));
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

async fn query_dot(
    server: &DnsServer,
    query: &[u8],
    expected_id: u16,
    fallback: &[SocketAddr],
) -> NetworkResult<ParsedResponse> {
    let (host, port) = parse_server_host_port(server)?;
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let address = resolve_server_socket(server, fallback).await?;
    let stream = tokio::time::timeout(
        DNS_TIMEOUT,
        meshvia_connect::platform::connect_tcp_addr(address),
    )
    .await
    .map_err(|_| NetworkError::new("dns_timeout", "连接 DoT 服务器超时"))?
    .map_err(|error| {
        NetworkError::with_detail("dns_io_error", "连接 DoT 服务器失败", error.to_string())
    })?;
    let server_name = rustls::pki_types::ServerName::try_from(bare)
        .map_err(|_| NetworkError::new("dns_server_invalid", "DoT 服务器名称无效"))?;
    let connector = tokio_rustls::TlsConnector::from(dot_tls_config());
    let mut tls = tokio::time::timeout(DNS_TIMEOUT, connector.connect(server_name, stream))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "DoT TLS 握手超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_tls_failed", "DoT TLS 握手失败", error.to_string())
        })?;
    let length = (query.len() as u16).to_be_bytes();
    tls.write_all(&length).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DoT 长度失败", error.to_string())
    })?;
    tls.write_all(query).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DoT 查询失败", error.to_string())
    })?;
    let mut len_buf = [0u8; 2];
    tokio::time::timeout(DNS_TIMEOUT, tls.read_exact(&mut len_buf))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DoT 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DoT 长度失败", error.to_string())
        })?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length == 0 || length > MAX_DNS_MESSAGE {
        return Err(NetworkError::new("dns_protocol_error", "DoT 响应长度无效"));
    }
    let mut response = vec![0u8; length];
    tokio::time::timeout(DNS_TIMEOUT, tls.read_exact(&mut response))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DoT 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DoT 响应失败", error.to_string())
        })?;
    let _ = port;
    let parsed = parse_response(&response, expected_id)?;
    Ok(ParsedResponse {
        addresses: parsed.addresses,
        ttl_seconds: parsed.ttl_seconds,
        rcode: parsed.rcode,
        cname_chain: parsed.cname_chain,
    })
}

async fn query_doh(
    server: &DnsServer,
    query: &[u8],
    expected_id: u16,
    fallback: &[SocketAddr],
) -> NetworkResult<ParsedResponse> {
    if !server.address.starts_with("https://") {
        return Err(NetworkError::new(
            "dns_server_invalid",
            "DoH 必须使用 https:// 地址",
        ));
    }
    let client = build_doh_client(server, fallback).await?;
    let response = client
        .post(server.address.trim())
        .header("content-type", "application/dns-message")
        .header("accept", "application/dns-message")
        .body(query.to_vec())
        .send()
        .await
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "DoH 请求失败", error.to_string())
        })?;
    if !response.status().is_success() {
        return Err(NetworkError::new(
            "dns_protocol_error",
            format!("DoH 服务器返回 HTTP {}", response.status()),
        ));
    }
    let bytes = response.bytes().await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "读取 DoH 响应失败", error.to_string())
    })?;
    if bytes.len() > MAX_DNS_MESSAGE {
        return Err(NetworkError::new("dns_protocol_error", "DoH 响应过大"));
    }
    let parsed = parse_response(&bytes, expected_id)?;
    Ok(ParsedResponse {
        addresses: parsed.addresses,
        ttl_seconds: parsed.ttl_seconds,
        rcode: parsed.rcode,
        cname_chain: parsed.cname_chain,
    })
}

// ── wire format ────────────────────────────────────────────────

pub fn encode_query(id: u16, host: &str, qtype: u16) -> NetworkResult<Vec<u8>> {
    if host.is_empty() || host.len() > 253 {
        return Err(NetworkError::new("dns_host_invalid", "域名格式无效"));
    }
    let mut message = Vec::with_capacity(64);
    message.extend_from_slice(&id.to_be_bytes());
    message.extend_from_slice(&0x0100u16.to_be_bytes()); // RD
    message.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    message.extend_from_slice(&0u16.to_be_bytes());
    message.extend_from_slice(&0u16.to_be_bytes());
    message.extend_from_slice(&0u16.to_be_bytes());
    for label in host.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(NetworkError::new("dns_host_invalid", "域名标签无效"));
        }
        message.push(label.len() as u8);
        message.extend_from_slice(label.as_bytes());
    }
    message.push(0);
    message.extend_from_slice(&qtype.to_be_bytes());
    message.extend_from_slice(&1u16.to_be_bytes()); // IN
    Ok(message)
}

struct ParsedDns {
    addresses: Vec<IpAddr>,
    ttl_seconds: u32,
    truncated: bool,
    rcode: u8,
    cname_chain: Vec<String>,
}

fn parse_name_safe(bytes: &[u8], start: usize) -> NetworkResult<(String, usize)> {
    let mut pos = start;
    let mut next_after = start;
    let mut jumped = false;
    let mut visited: Vec<usize> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut total_len = 0usize;
    let mut steps = 0usize;
    loop {
        steps += 1;
        if steps > 256 {
            return Err(NetworkError::new("dns_protocol_error", "DNS 压缩指针循环"));
        }
        if pos >= bytes.len() {
            return Err(NetworkError::new("dns_protocol_error", "DNS 名称越界"));
        }
        let length = bytes[pos];
        if length & 0xC0 == 0xC0 {
            if pos + 1 >= bytes.len() {
                return Err(NetworkError::new("dns_protocol_error", "DNS 压缩指针越界"));
            }
            let target = (usize::from(length & 0x3F) << 8) | usize::from(bytes[pos + 1]);
            if target >= bytes.len() {
                return Err(NetworkError::new("dns_protocol_error", "DNS 压缩指针越界"));
            }
            if target == pos || visited.contains(&target) || visited.len() >= 32 {
                return Err(NetworkError::new("dns_protocol_error", "DNS 压缩指针循环"));
            }
            visited.push(pos);
            if !jumped {
                next_after = pos + 2;
                jumped = true;
            }
            pos = target;
            continue;
        }
        if length & 0xC0 != 0 {
            return Err(NetworkError::new("dns_protocol_error", "DNS 名称标签无效"));
        }
        let label_len = usize::from(length);
        if label_len == 0 {
            if !jumped {
                next_after = pos + 1;
            }
            break;
        }
        if pos + 1 + label_len > bytes.len() {
            return Err(NetworkError::new("dns_protocol_error", "DNS 名称越界"));
        }
        let label = std::str::from_utf8(&bytes[pos + 1..pos + 1 + label_len])
            .map_err(|_| NetworkError::new("dns_protocol_error", "DNS 标签编码无效"))?;
        total_len += 1 + label_len;
        if total_len > 253 || labels.len() >= 128 {
            return Err(NetworkError::new("dns_protocol_error", "DNS 名称过长"));
        }
        labels.push(label.to_ascii_lowercase());
        pos += 1 + label_len;
    }
    Ok((labels.join("."), next_after))
}

fn parse_response(bytes: &[u8], expected_id: u16) -> NetworkResult<ParsedDns> {
    if bytes.len() < 12 || bytes.len() > MAX_DNS_MESSAGE {
        return Err(NetworkError::new(
            "dns_protocol_error",
            "DNS 响应过短或过大",
        ));
    }
    let id = u16::from_be_bytes([bytes[0], bytes[1]]);
    if id != expected_id {
        return Err(NetworkError::new(
            "dns_protocol_error",
            "DNS 响应 id 不匹配",
        ));
    }
    let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
    if flags & 0x8000 == 0 {
        return Err(NetworkError::new(
            "dns_protocol_error",
            "DNS 响应缺少 QR 标记",
        ));
    }
    let rcode = (flags & 0x000F) as u8;
    let truncated = flags & 0x0200 != 0;
    let qdcount = u16::from_be_bytes([bytes[4], bytes[5]]);
    let ancount = u16::from_be_bytes([bytes[6], bytes[7]]);
    if qdcount > 16 || ancount > 1024 {
        return Err(NetworkError::new("dns_protocol_error", "DNS 计数过大"));
    }
    let mut pos = 12usize;
    for _ in 0..qdcount {
        let (_, next) = parse_name_safe(bytes, pos)?;
        pos = next;
        if pos + 4 > bytes.len() {
            return Err(NetworkError::new("dns_protocol_error", "DNS 问题区被截断"));
        }
        pos += 4;
    }
    let mut addresses = Vec::new();
    let mut min_ttl: u32 = u32::MAX;
    let mut cname_chain: Vec<String> = Vec::new();
    for _ in 0..ancount {
        let (_, next) = parse_name_safe(bytes, pos)?;
        pos = next;
        if pos + 10 > bytes.len() {
            return Err(NetworkError::new("dns_protocol_error", "DNS 回答区被截断"));
        }
        let rtype = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
        let class = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]);
        let ttl = u32::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]);
        let rdlength = u16::from_be_bytes([bytes[pos + 8], bytes[pos + 9]]) as usize;
        let rdata_start = pos + 10;
        if rdata_start + rdlength > bytes.len() {
            return Err(NetworkError::new(
                "dns_protocol_error",
                "DNS 记录数据被截断",
            ));
        }
        let data = &bytes[rdata_start..rdata_start + rdlength];
        if class == 1 {
            if rtype == 1 && rdlength == 4 {
                addresses.push(IpAddr::V4(Ipv4Addr::new(
                    data[0], data[1], data[2], data[3],
                )));
                min_ttl = min_ttl.min(ttl);
            } else if rtype == 28 && rdlength == 16 {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(data);
                addresses.push(IpAddr::V6(Ipv6Addr::from(octets)));
                min_ttl = min_ttl.min(ttl);
            } else if rtype == 5 {
                let (target, name_end) = parse_name_safe(bytes, rdata_start)?;
                if name_end > rdata_start + rdlength {
                    return Err(NetworkError::new(
                        "dns_protocol_error",
                        "DNS CNAME 数据无效",
                    ));
                }
                if !cname_chain.contains(&target) {
                    cname_chain.push(target);
                }
                min_ttl = min_ttl.min(ttl);
            }
        }
        pos = rdata_start + rdlength;
    }
    Ok(ParsedDns {
        addresses,
        ttl_seconds: if min_ttl == u32::MAX { 60 } else { min_ttl },
        truncated,
        rcode,
        cname_chain,
    })
}

fn cache_key(host: &str, qtype: u16) -> String {
    format!("{host}\u{0}{qtype}")
}

fn suffix_matches(host: &str, suffix: &str) -> bool {
    host == suffix
        || host
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Parse `scutil --dns` output into default and domain-scoped resolver lists.
fn is_virtual_tun_dns(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4 == muxlayer_native_tun::config::TUN_IPV4_DNS)
        || matches!(address, IpAddr::V6(v6) if v6 == muxlayer_native_tun::config::TUN_IPV6_DNS)
}

fn filter_virtual_resolvers(resolvers: &mut SystemDnsResolvers) {
    resolvers
        .default
        .retain(|address| !is_virtual_tun_dns(address.ip()));
    for scoped in &mut resolvers.scoped {
        scoped
            .servers
            .retain(|address| !is_virtual_tun_dns(address.ip()));
    }
    resolvers.scoped.retain(|scoped| !scoped.servers.is_empty());
}

/// Combines the live system snapshot with the captured physical snapshot.
/// The live snapshot wins when it has usable resolvers (dynamic Wi-Fi/VPN
/// changes); the captured snapshot only fills gaps caused by MuxLayer's own
/// virtual TUN resolver hiding the physical configuration.
fn merge_system_resolvers(
    mut live: SystemDnsResolvers,
    captured: SystemDnsResolvers,
) -> SystemDnsResolvers {
    if live.default.is_empty() {
        live.default = captured.default;
    }
    for scoped in captured.scoped {
        if !live.scoped.iter().any(|item| item.domain == scoped.domain) {
            live.scoped.push(scoped);
        }
    }
    filter_virtual_resolvers(&mut live);
    live
}

fn reject_virtual_upstream(address: SocketAddr) -> NetworkResult<()> {
    if is_virtual_tun_dns(address.ip()) {
        return Err(NetworkError::new(
            "dns_server_self_loop",
            "DNS 服务器地址为 MuxLayer 虚拟解析器，已拒绝以防止递归",
        ));
    }
    Ok(())
}

#[cfg(test)]
static TEST_TLS_ROOTS: StdMutex<Vec<Vec<u8>>> = StdMutex::new(Vec::new());

#[cfg(test)]
fn install_test_tls_root(der: Vec<u8>) {
    TEST_TLS_ROOTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(der);
}

#[cfg(test)]
fn test_tls_roots() -> Vec<Vec<u8>> {
    TEST_TLS_ROOTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub fn parse_scutil_dns(text: &str) -> SystemDnsResolvers {
    let mut result = SystemDnsResolvers::default();
    let mut current_domain: Option<String> = None;
    let mut current_servers: Vec<SocketAddr> = Vec::new();
    let flush =
        |domain: Option<String>, servers: Vec<SocketAddr>, result: &mut SystemDnsResolvers| {
            if servers.is_empty() {
                return;
            }
            match domain {
                Some(domain) if !domain.is_empty() => {
                    if !result.scoped.iter().any(|item| item.domain == domain) {
                        result.scoped.push(ScopedSystemResolver { domain, servers });
                    }
                }
                _ => {
                    if result.default.is_empty() {
                        result.default = servers;
                    }
                }
            }
        };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("resolver #") {
            flush(
                current_domain.take(),
                std::mem::take(&mut current_servers),
                &mut result,
            );
            continue;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim();
            if key == "domain" {
                current_domain = Some(
                    value
                        .trim()
                        .trim_start_matches('.')
                        .trim_end_matches('.')
                        .to_ascii_lowercase(),
                );
            } else if key.starts_with("nameserver[") {
                let bare = value.trim().split('%').next().unwrap_or("").trim();
                if let Ok(ip) = bare.parse::<IpAddr>() {
                    if is_virtual_tun_dns(ip) {
                        continue;
                    }
                    let address = SocketAddr::new(ip, 53);
                    if !current_servers.contains(&address) {
                        current_servers.push(address);
                    }
                }
            }
        }
    }
    flush(current_domain.take(), current_servers, &mut result);
    result
}

/// Parse a classic resolv.conf nameserver list.
pub fn parse_resolv_conf(text: &str) -> SystemDnsResolvers {
    let mut result = SystemDnsResolvers::default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver") {
            if let Some(value) = parts.next() {
                if let Ok(ip) = value.parse::<IpAddr>() {
                    if is_virtual_tun_dns(ip) {
                        continue;
                    }
                    let address = SocketAddr::new(ip, 53);
                    if !result.default.contains(&address) {
                        result.default.push(address);
                    }
                }
            }
        }
    }
    result
}

async fn load_system_resolvers() -> SystemDnsResolvers {
    if cfg!(target_os = "macos") {
        let output = tokio::task::spawn_blocking(|| {
            std::process::Command::new("/usr/sbin/scutil")
                .arg("--dns")
                .output()
                .ok()
        })
        .await
        .ok()
        .flatten();
        if let Some(output) = output {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                let parsed = parse_scutil_dns(&text);
                if !parsed.default.is_empty() || !parsed.scoped.is_empty() {
                    return parsed;
                }
            }
        }
    }
    std::fs::read_to_string("/etc/resolv.conf")
        .map(|text| parse_resolv_conf(&text))
        .unwrap_or_default()
}

fn select_system_servers(resolvers: &SystemDnsResolvers, host: &str) -> Vec<SocketAddr> {
    let mut best: Option<(usize, &ScopedSystemResolver)> = None;
    for scoped in &resolvers.scoped {
        if suffix_matches(host, &scoped.domain)
            && best
                .map(|(length, _)| scoped.domain.len() > length)
                .unwrap_or(true)
        {
            best = Some((scoped.domain.len(), scoped));
        }
    }
    let chosen = match best {
        Some((_, scoped)) => scoped.servers.clone(),
        None => resolvers.default.clone(),
    };
    if chosen.is_empty() {
        resolvers.default.clone()
    } else {
        chosen
    }
}

async fn query_server_record(
    server: &DnsServer,
    host: &str,
    qtype: u16,
    query_id: &AtomicU16,
    fallback: &[SocketAddr],
) -> NetworkResult<ParsedResponse> {
    let id = next_query_id(query_id);
    let query = encode_query(id, host, qtype)?;
    match server.protocol {
        DnsServerProtocol::Udp => query_udp_tcp(server, &query, id, false, fallback).await,
        DnsServerProtocol::Tcp => query_udp_tcp(server, &query, id, true, fallback).await,
        DnsServerProtocol::Dot => query_dot(server, &query, id, fallback).await,
        DnsServerProtocol::Doh => query_doh(server, &query, id, fallback).await,
    }
}

async fn query_addr_detailed(
    address: SocketAddr,
    query: &[u8],
    expected_id: u16,
    prefer_tcp: bool,
) -> NetworkResult<ParsedResponse> {
    reject_virtual_upstream(address)?;
    if prefer_tcp {
        return query_tcp_at(address, query, expected_id).await;
    }
    let bind = if address.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0u16; 8], 0))
    };
    let socket = meshvia_connect::platform::bind_udp(bind)
        .await
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "绑定 DNS UDP 套接字失败", error.to_string())
        })?;
    socket.send_to(query, address).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "发送 DNS 查询失败", error.to_string())
    })?;
    let mut buffer = vec![0u8; 4096];
    let (read, _) = tokio::time::timeout(DNS_TIMEOUT, socket.recv_from(&mut buffer))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "DNS 查询超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS 响应失败", error.to_string())
        })?;
    let parsed = parse_response(&buffer[..read], expected_id)?;
    if parsed.truncated {
        return query_tcp_at(address, query, expected_id).await;
    }
    Ok(ParsedResponse {
        addresses: parsed.addresses,
        ttl_seconds: parsed.ttl_seconds,
        rcode: parsed.rcode,
        cname_chain: parsed.cname_chain,
    })
}

fn validate_raw_response(
    question: &meshvia_gateway::dns_wire::DnsQuestion,
    response: &[u8],
) -> NetworkResult<()> {
    meshvia_gateway::dns_wire::validate_response(question, response).map_err(|error| {
        NetworkError::with_detail(
            "dns_protocol_error",
            "DNS 响应校验失败",
            format!("{error:?}"),
        )
    })
}

async fn raw_tcp_validated(
    address: SocketAddr,
    query: &[u8],
    question: &meshvia_gateway::dns_wire::DnsQuestion,
) -> NetworkResult<Vec<u8>> {
    let response = raw_tcp_exchange(address, query).await?;
    validate_raw_response(question, &response)?;
    Ok(response)
}

async fn raw_exchange_addr(
    address: SocketAddr,
    query: &[u8],
    question: &meshvia_gateway::dns_wire::DnsQuestion,
    prefer_tcp: bool,
) -> NetworkResult<Vec<u8>> {
    reject_virtual_upstream(address)?;
    if prefer_tcp {
        return raw_tcp_validated(address, query, question).await;
    }
    let bind = if address.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0u16; 8], 0))
    };
    let socket = meshvia_connect::platform::bind_udp(bind)
        .await
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "绑定 DNS UDP 套接字失败", error.to_string())
        })?;
    socket.send_to(query, address).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "发送 DNS 查询失败", error.to_string())
    })?;
    let mut buffer = vec![0u8; MAX_DNS_MESSAGE + 1];
    let (read, _) = tokio::time::timeout(DNS_TIMEOUT, socket.recv_from(&mut buffer))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "DNS 转发超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS 响应失败", error.to_string())
        })?;
    if read > MAX_DNS_MESSAGE {
        return Err(NetworkError::new("dns_protocol_error", "DNS 响应过大"));
    }
    let response = buffer[..read].to_vec();
    validate_raw_response(question, &response)?;
    if response.len() >= 4 && response[2] & 0x02 != 0 {
        return raw_tcp_validated(address, query, question).await;
    }
    Ok(response)
}

async fn raw_tcp_exchange(address: SocketAddr, query: &[u8]) -> NetworkResult<Vec<u8>> {
    let mut stream = tokio::time::timeout(
        DNS_TIMEOUT,
        meshvia_connect::platform::connect_tcp_addr(address),
    )
    .await
    .map_err(|_| NetworkError::new("dns_timeout", "连接 DNS TCP 服务器超时"))?
    .map_err(|error| {
        NetworkError::with_detail("dns_io_error", "连接 DNS TCP 服务器失败", error.to_string())
    })?;
    let length = (query.len() as u16).to_be_bytes();
    stream.write_all(&length).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DNS TCP 长度失败", error.to_string())
    })?;
    stream.write_all(query).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DNS TCP 查询失败", error.to_string())
    })?;
    let mut len_buf = [0u8; 2];
    tokio::time::timeout(DNS_TIMEOUT, stream.read_exact(&mut len_buf))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DNS TCP 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS TCP 长度失败", error.to_string())
        })?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length == 0 || length > MAX_DNS_MESSAGE {
        return Err(NetworkError::new(
            "dns_protocol_error",
            "DNS TCP 响应长度无效",
        ));
    }
    let mut response = vec![0u8; length];
    tokio::time::timeout(DNS_TIMEOUT, stream.read_exact(&mut response))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DNS TCP 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DNS TCP 响应失败", error.to_string())
        })?;
    Ok(response)
}

async fn raw_exchange_server(
    server: &DnsServer,
    query: &[u8],
    question: &meshvia_gateway::dns_wire::DnsQuestion,
    fallback: &[SocketAddr],
) -> NetworkResult<Vec<u8>> {
    let response = match server.protocol {
        DnsServerProtocol::Udp => {
            raw_exchange_addr(
                resolve_server_socket(server, fallback).await?,
                query,
                question,
                false,
            )
            .await?
        }
        DnsServerProtocol::Tcp => {
            raw_exchange_addr(
                resolve_server_socket(server, fallback).await?,
                query,
                question,
                true,
            )
            .await?
        }
        DnsServerProtocol::Dot => {
            let response = raw_dot_exchange(server, query, fallback).await?;
            validate_raw_response(question, &response)?;
            response
        }
        DnsServerProtocol::Doh => {
            if !server.address.starts_with("https://") {
                return Err(NetworkError::new(
                    "dns_server_invalid",
                    "DoH 必须使用 https:// 地址",
                ));
            }
            let client = build_doh_client(server, fallback).await?;
            let response = client
                .post(server.address.trim())
                .header("content-type", "application/dns-message")
                .header("accept", "application/dns-message")
                .body(query.to_vec())
                .send()
                .await
                .map_err(|error| {
                    NetworkError::with_detail("dns_io_error", "DoH 请求失败", error.to_string())
                })?;
            if !response.status().is_success() {
                return Err(NetworkError::new(
                    "dns_protocol_error",
                    format!("DoH 服务器返回 HTTP {}", response.status()),
                ));
            }
            let bytes = response.bytes().await.map_err(|error| {
                NetworkError::with_detail("dns_io_error", "读取 DoH 响应失败", error.to_string())
            })?;
            if bytes.len() > MAX_DNS_MESSAGE {
                return Err(NetworkError::new("dns_protocol_error", "DoH 响应过大"));
            }
            validate_raw_response(question, &bytes)?;
            bytes.to_vec()
        }
    };
    Ok(response)
}

async fn raw_dot_exchange(
    server: &DnsServer,
    query: &[u8],
    fallback: &[SocketAddr],
) -> NetworkResult<Vec<u8>> {
    let (host, _port) = parse_server_host_port(server)?;
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let address = resolve_server_socket(server, fallback).await?;
    let stream = tokio::time::timeout(
        DNS_TIMEOUT,
        meshvia_connect::platform::connect_tcp_addr(address),
    )
    .await
    .map_err(|_| NetworkError::new("dns_timeout", "连接 DoT 服务器超时"))?
    .map_err(|error| {
        NetworkError::with_detail("dns_io_error", "连接 DoT 服务器失败", error.to_string())
    })?;
    let server_name = rustls::pki_types::ServerName::try_from(bare)
        .map_err(|_| NetworkError::new("dns_server_invalid", "DoT 服务器名称无效"))?;
    let connector = tokio_rustls::TlsConnector::from(dot_tls_config());
    let mut tls = tokio::time::timeout(DNS_TIMEOUT, connector.connect(server_name, stream))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "DoT TLS 握手超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_tls_failed", "DoT TLS 握手失败", error.to_string())
        })?;
    let length = (query.len() as u16).to_be_bytes();
    tls.write_all(&length).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DoT 长度失败", error.to_string())
    })?;
    tls.write_all(query).await.map_err(|error| {
        NetworkError::with_detail("dns_io_error", "写入 DoT 查询失败", error.to_string())
    })?;
    let mut len_buf = [0u8; 2];
    tokio::time::timeout(DNS_TIMEOUT, tls.read_exact(&mut len_buf))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DoT 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DoT 长度失败", error.to_string())
        })?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length == 0 || length > MAX_DNS_MESSAGE {
        return Err(NetworkError::new("dns_protocol_error", "DoT 响应长度无效"));
    }
    let mut response = vec![0u8; length];
    tokio::time::timeout(DNS_TIMEOUT, tls.read_exact(&mut response))
        .await
        .map_err(|_| NetworkError::new("dns_timeout", "读取 DoT 响应超时"))?
        .map_err(|error| {
            NetworkError::with_detail("dns_io_error", "读取 DoT 响应失败", error.to_string())
        })?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DnsServer, DnsServerProtocol};
    use std::sync::atomic::AtomicUsize;
    use tokio::net::UdpSocket;

    struct TestDnsServer {
        addr: SocketAddr,
        queries: Arc<AtomicUsize>,
        cancel: tokio_util::sync::CancellationToken,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for TestDnsServer {
        fn drop(&mut self) {
            self.cancel.cancel();
            self.task.abort();
        }
    }

    async fn spawn_dns_server(answers: Vec<IpAddr>, rcode: u8) -> TestDnsServer {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let queries = Arc::new(AtomicUsize::new(0));
        let queries_task = queries.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let mut buffer = vec![0u8; 4096];
            loop {
                let received = tokio::select! {
                    _ = token.cancelled() => break,
                    result = socket.recv_from(&mut buffer) => result,
                };
                let Ok((read, peer)) = received else { break };
                queries_task.fetch_add(1, Ordering::SeqCst);
                let query = &buffer[..read];
                if query.len() < 12 {
                    continue;
                }
                // Parse question section length by scanning the name.
                let mut pos = 12;
                while pos < query.len() && query[pos] != 0 {
                    pos += 1 + usize::from(query[pos]);
                }
                pos += 1 + 4;
                if pos > query.len() {
                    continue;
                }
                let qtype = u16::from_be_bytes([query[pos - 4], query[pos - 3]]);
                let question = &query[12..pos];
                let mut response = Vec::new();
                response.extend_from_slice(&query[0..2]);
                let flags: u16 = 0x8180 | u16::from(rcode);
                response.extend_from_slice(&flags.to_be_bytes());
                response.extend_from_slice(&1u16.to_be_bytes());
                let matching: Vec<&IpAddr> = answers
                    .iter()
                    .filter(|address| {
                        matches!((address, qtype), (IpAddr::V4(_), 1) | (IpAddr::V6(_), 28))
                    })
                    .collect();
                response.extend_from_slice(&(matching.len() as u16).to_be_bytes());
                response.extend_from_slice(&0u16.to_be_bytes());
                response.extend_from_slice(&0u16.to_be_bytes());
                response.extend_from_slice(question);
                for address in matching {
                    response.extend_from_slice(&[0xC0, 0x0C]);
                    match address {
                        IpAddr::V4(v4) => {
                            response.extend_from_slice(&1u16.to_be_bytes());
                            response.extend_from_slice(&1u16.to_be_bytes());
                            response.extend_from_slice(&60u32.to_be_bytes());
                            response.extend_from_slice(&4u16.to_be_bytes());
                            response.extend_from_slice(&v4.octets());
                        }
                        IpAddr::V6(v6) => {
                            response.extend_from_slice(&28u16.to_be_bytes());
                            response.extend_from_slice(&1u16.to_be_bytes());
                            response.extend_from_slice(&60u32.to_be_bytes());
                            response.extend_from_slice(&16u16.to_be_bytes());
                            response.extend_from_slice(&v6.octets());
                        }
                    }
                }
                let _ = socket.send_to(&response, peer).await;
            }
        });
        TestDnsServer {
            addr,
            queries,
            cancel,
            task,
        }
    }

    fn udp_server(id: &str, addr: SocketAddr) -> DnsServer {
        DnsServer {
            id: id.to_owned(),
            name: format!("测试 DNS {id}"),
            protocol: DnsServerProtocol::Udp,
            address: addr.to_string(),
            via: None,
        }
    }

    #[test]
    fn wire_codec_encodes_query_and_parses_compressed_answers() {
        let query = encode_query(0x1234, "example.com", 1).unwrap();
        assert_eq!(&query[..2], &[0x12, 0x34]);
        assert_eq!(&query[2..4], &0x0100u16.to_be_bytes());
        assert_eq!(query[query.len() - 4..], [0, 1, 0, 1]);
        assert!(encode_query(1, "", 1).is_err());
        assert!(encode_query(1, "a..b", 1).is_err());

        // Build a response with an A answer and a CNAME using compression.
        let mut response = Vec::new();
        response.extend_from_slice(&0x1234u16.to_be_bytes());
        response.extend_from_slice(&0x8180u16.to_be_bytes());
        response.extend_from_slice(&1u16.to_be_bytes());
        response.extend_from_slice(&2u16.to_be_bytes());
        response.extend_from_slice(&0u16.to_be_bytes());
        response.extend_from_slice(&0u16.to_be_bytes());
        // question
        response.extend_from_slice(b"\x07example\x03com\x00");
        response.extend_from_slice(&[0, 1, 0, 1]);
        // CNAME www.example.com -> example.com (pointer)
        response.extend_from_slice(b"\x03www\xc0\x0c");
        response.extend_from_slice(&5u16.to_be_bytes());
        response.extend_from_slice(&1u16.to_be_bytes());
        response.extend_from_slice(&120u32.to_be_bytes());
        response.extend_from_slice(&2u16.to_be_bytes());
        response.extend_from_slice(&[0xC0, 0x0C]);
        // A record
        response.extend_from_slice(&[0xC0, 0x29]);
        response.extend_from_slice(&1u16.to_be_bytes());
        response.extend_from_slice(&1u16.to_be_bytes());
        response.extend_from_slice(&42u32.to_be_bytes());
        response.extend_from_slice(&4u16.to_be_bytes());
        response.extend_from_slice(&[10, 0, 0, 9]);
        let parsed = parse_response(&response, 0x1234).unwrap();
        assert_eq!(
            parsed.addresses,
            vec!["10.0.0.9".parse::<IpAddr>().unwrap()]
        );
        assert_eq!(parsed.ttl_seconds, 42);
        assert!(parse_response(&response, 0x9999).is_err());
    }

    #[tokio::test]
    async fn udp_resolution_caches_and_applies_split_and_family_filters() {
        let server_a = spawn_dns_server(
            vec!["10.0.0.1".parse().unwrap(), "2001:db8::1".parse().unwrap()],
            0,
        )
        .await;
        let server_b = spawn_dns_server(vec!["10.9.9.9".parse().unwrap()], 0).await;
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![
                udp_server("a", server_a.addr),
                udp_server("b", server_b.addr),
            ],
            split: vec![crate::config::DnsSplitRule {
                suffix: "corp.test".to_owned(),
                server_id: "b".to_owned(),
            }],
            cache: true,
            cache_ttl_seconds: 300,
            ipv4: true,
            ipv6: true,
            leak_policy: DnsLeakPolicy::FailClosed,
            fake_ip: false,
            hosts: Default::default(),
        };
        let runtime = DnsRuntime::new(config.clone());
        let first = runtime.lookup("www.example.test").await.unwrap();
        assert_eq!(
            first.addresses,
            vec!["10.0.0.1".to_owned(), "2001:db8::1".to_owned()]
        );
        assert!(!first.cached);
        assert_eq!(first.source, "dns:测试 DNS a");
        let queries_after_first = server_a.queries.load(Ordering::SeqCst);
        assert!(queries_after_first >= 2, "A and AAAA queries expected");
        let second = runtime.lookup("www.example.test").await.unwrap();
        assert!(second.cached);
        assert_eq!(server_a.queries.load(Ordering::SeqCst), queries_after_first);
        assert_eq!(runtime.cache_len(), 1);
        // Hints map IP back to the hostname.
        let hints = runtime.cache_hints();
        assert_eq!(
            hints.get(&"10.0.0.1".parse().unwrap()).unwrap(),
            "www.example.test"
        );

        // Split DNS picks server B for the corp.test suffix.
        let split = runtime.lookup("api.corp.test").await.unwrap();
        assert_eq!(split.addresses, vec!["10.9.9.9".to_owned()]);
        assert_eq!(split.source, "dns:测试 DNS b");

        // IPv4-only filter drops AAAA results.
        let mut v4_only = config.clone();
        v4_only.ipv4 = true;
        v4_only.ipv6 = false;
        let runtime_v4 = DnsRuntime::new(v4_only);
        let v4 = runtime_v4.lookup("only.v4.test").await.unwrap();
        assert!(v4.addresses.iter().all(|addr| !addr.contains(':')));
    }

    #[tokio::test]
    async fn nxdomain_and_unreachable_server_fail_closed() {
        let nx = spawn_dns_server(Vec::new(), 3).await;
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![udp_server("nx", nx.addr)],
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        let error = runtime.lookup("missing.test").await.unwrap_err();
        assert_eq!(error.code, "dns_resolution_failed");

        let closed = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        let unreachable = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![udp_server("down", closed_addr)],
            leak_policy: DnsLeakPolicy::FailClosed,
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(unreachable);
        let error = runtime.lookup("some.example.test").await.unwrap_err();
        assert!(
            matches!(
                error.code.as_str(),
                "dns_timeout" | "dns_io_error" | "dns_resolution_failed"
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn localhost_and_literals_resolve_without_dns_queries() {
        let server = spawn_dns_server(vec!["10.0.0.1".parse().unwrap()], 0).await;
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![udp_server("a", server.addr)],
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        let literal = runtime.lookup("127.0.0.1").await.unwrap();
        assert_eq!(literal.addresses, vec!["127.0.0.1".to_owned()]);
        assert_eq!(literal.source, "literal");
        let local = runtime.lookup("localhost").await.unwrap();
        assert!(local
            .addresses
            .iter()
            .any(|addr| addr == "127.0.0.1" || addr == "::1"));
        assert_eq!(server.queries.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn outbound_route_and_via_are_explicitly_unsupported() {
        let config = DnsConfig {
            default_route: DnsRoute::Outbound {
                id: "node_a".to_owned(),
            },
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        let error = runtime.lookup("example.test").await.unwrap_err();
        assert_eq!(error.code, "dns_outbound_route_unsupported");

        let mut via_config = DnsConfig {
            default_route: DnsRoute::Direct,
            ..DnsConfig::default()
        };
        let mut server = udp_server("a", "127.0.0.1:9".parse().unwrap());
        server.via = Some("node_a".to_owned());
        via_config.servers.push(server);
        let runtime = DnsRuntime::new(via_config);
        let error = runtime.lookup("example.test").await.unwrap_err();
        assert_eq!(error.code, "dns_via_outbound_unsupported");
    }

    #[tokio::test]
    async fn hosts_overrides_resolve_locally_and_respect_family_policy() {
        let mut config = DnsConfig {
            default_route: DnsRoute::Direct,
            ..DnsConfig::default()
        };
        config.hosts.insert(
            "cdn.local.test".to_owned(),
            vec!["10.20.30.40".to_owned(), "2001:db8::40".to_owned()],
        );
        let runtime = DnsRuntime::new(config.clone());
        let result = runtime.lookup("CDN.local.test").await.unwrap();
        assert_eq!(result.source, "hosts");
        assert!(!result.cached);
        assert_eq!(
            result.addresses,
            vec!["10.20.30.40".to_owned(), "2001:db8::40".to_owned()]
        );
        // No upstream server is configured, so success proves no DNS query.
        assert_eq!(runtime.stats.queries.load(Ordering::Relaxed), 0);
        config.ipv6 = false;
        let runtime_v4 = DnsRuntime::new(config);
        let result = runtime_v4.lookup("cdn.local.test").await.unwrap();
        assert_eq!(result.addresses, vec!["10.20.30.40".to_owned()]);
    }

    fn parse_question_parts(query: &[u8]) -> Option<(String, u16, usize)> {
        if query.len() < 12 {
            return None;
        }
        let mut pos = 12;
        let mut labels = Vec::new();
        while pos < query.len() {
            let len = usize::from(query[pos]);
            pos += 1;
            if len == 0 {
                break;
            }
            if pos + len > query.len() {
                return None;
            }
            labels.push(String::from_utf8_lossy(&query[pos..pos + len]).to_ascii_lowercase());
            pos += len;
        }
        if pos + 4 > query.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([query[pos], query[pos + 1]]);
        Some((labels.join("."), qtype, pos + 4))
    }

    fn encode_test_name(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in name.split('.') {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    fn test_answer_record(owner: &str, rtype: u16, ttl: u32, rdata: &[u8]) -> Vec<u8> {
        let mut out = encode_test_name(owner);
        out.extend_from_slice(&rtype.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&ttl.to_be_bytes());
        out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        out.extend_from_slice(rdata);
        out
    }

    async fn spawn_cname_dns_server() -> TestDnsServer {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let queries = Arc::new(AtomicUsize::new(0));
        let counter = queries.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let mut buffer = vec![0u8; 4096];
            loop {
                let received = tokio::select! {
                    _ = token.cancelled() => break,
                    result = socket.recv_from(&mut buffer) => result,
                };
                let Ok((read, peer)) = received else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                let query = &buffer[..read];
                let Some((qname, qtype, question_end)) = parse_question_parts(query) else {
                    continue;
                };
                let mut response = Vec::new();
                response.extend_from_slice(&query[0..2]);
                if qname == "missing.test" {
                    response.extend_from_slice(&0x8183u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&query[12..question_end]);
                } else if qname == "alias.test" && qtype == 1 {
                    response.extend_from_slice(&0x8180u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&2u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&query[12..question_end]);
                    response.extend_from_slice(&test_answer_record(
                        "alias.test",
                        5,
                        42,
                        &encode_test_name("edge.test"),
                    ));
                    response.extend_from_slice(&test_answer_record(
                        "edge.test",
                        1,
                        42,
                        &[10, 0, 0, 8],
                    ));
                } else if qtype == 1 {
                    response.extend_from_slice(&0x8180u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&query[12..question_end]);
                    response.extend_from_slice(&test_answer_record(&qname, 1, 5, &[127, 0, 0, 1]));
                } else {
                    response.extend_from_slice(&0x8180u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&query[12..question_end]);
                }
                let _ = socket.send_to(&response, peer).await;
            }
        });
        TestDnsServer {
            addr,
            queries,
            cancel,
            task,
        }
    }

    async fn spawn_raw_udp_server(wrong_id: bool) -> TestDnsServer {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let queries = Arc::new(AtomicUsize::new(0));
        let counter = queries.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let mut buffer = vec![0u8; 4096];
            loop {
                let received = tokio::select! {
                    _ = token.cancelled() => break,
                    result = socket.recv_from(&mut buffer) => result,
                };
                let Ok((read, peer)) = received else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                let query = &buffer[..read];
                let Some((qname, _qtype, question_end)) = parse_question_parts(query) else {
                    continue;
                };
                let mut response = Vec::new();
                response.extend_from_slice(&query[0..2]);
                if wrong_id {
                    response[1] ^= 0x7f;
                }
                response.extend_from_slice(&0x8180u16.to_be_bytes());
                response.extend_from_slice(&1u16.to_be_bytes());
                response.extend_from_slice(&1u16.to_be_bytes());
                response.extend_from_slice(&0u16.to_be_bytes());
                response.extend_from_slice(&0u16.to_be_bytes());
                response.extend_from_slice(&query[12..question_end]);
                response.extend_from_slice(&test_answer_record(&qname, 1, 30, &[10, 1, 2, 3]));
                let _ = socket.send_to(&response, peer).await;
            }
        });
        TestDnsServer {
            addr,
            queries,
            cancel,
            task,
        }
    }

    async fn spawn_raw_tcp_server() -> TestDnsServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let queries = Arc::new(AtomicUsize::new(0));
        let counter = queries.clone();
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    _ = token.cancelled() => break,
                    result = listener.accept() => result,
                };
                let Ok((mut stream, _)) = accepted else { break };
                let counter = counter.clone();
                tokio::spawn(async move {
                    let mut len_buf = [0u8; 2];
                    if stream.read_exact(&mut len_buf).await.is_err() {
                        return;
                    }
                    let length = u16::from_be_bytes(len_buf) as usize;
                    let mut query = vec![0u8; length];
                    if stream.read_exact(&mut query).await.is_err() {
                        return;
                    }
                    counter.fetch_add(1, Ordering::SeqCst);
                    let Some((qname, _qtype, question_end)) = parse_question_parts(&query) else {
                        return;
                    };
                    let mut response = Vec::new();
                    response.extend_from_slice(&query[0..2]);
                    response.extend_from_slice(&0x8180u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&1u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&0u16.to_be_bytes());
                    response.extend_from_slice(&query[12..question_end]);
                    response.extend_from_slice(&test_answer_record(&qname, 1, 30, &[10, 9, 8, 7]));
                    let framed_len = (response.len() as u16).to_be_bytes();
                    let _ = stream.write_all(&framed_len).await;
                    let _ = stream.write_all(&response).await;
                });
            }
        });
        TestDnsServer {
            addr,
            queries,
            cancel,
            task,
        }
    }

    #[test]
    fn scutil_skips_native_tun_virtual_resolver_in_active_configuration() {
        let scutil = "DNS configuration\n\nresolver #1\n  search domain[0] : lan\n  nameserver[0] : 172.19.0.2\n  flags    : Supplemental, Request A records\n  order    : 1\n\nresolver #2\n  nameserver[0] : 223.5.5.5\n  nameserver[1] : 119.29.29.29\n  flags    : Request A records\n\nDNS configuration (for scoped queries)\n\nresolver #1\n  nameserver[0] : 172.19.0.2\n  if_index : 29 (utun9)\n  flags    : Scoped\n";
        let parsed = parse_scutil_dns(scutil);
        assert_eq!(
            parsed.default,
            vec![
                "223.5.5.5:53".parse::<SocketAddr>().unwrap(),
                "119.29.29.29:53".parse::<SocketAddr>().unwrap()
            ]
        );
        assert!(parsed.scoped.is_empty());
    }

    #[test]
    fn parses_scutil_and_resolv_conf_resolver_lists() {
        let scutil = "DNS configuration\n\nresolver #1\n  search domain[0] : lan\n  nameserver[0] : 223.5.5.5\n  nameserver[1] : 119.29.29.29\n  flags    : Request A records\n\nresolver #2\n  domain   : corp.test\n  nameserver[0] : 10.0.0.53\n  reach    : 0x00000002 (Reachable)\n";
        let parsed = parse_scutil_dns(scutil);
        assert_eq!(
            parsed.default,
            vec![
                "223.5.5.5:53".parse::<SocketAddr>().unwrap(),
                "119.29.29.29:53".parse::<SocketAddr>().unwrap()
            ]
        );
        assert_eq!(parsed.scoped.len(), 1);
        assert_eq!(parsed.scoped[0].domain, "corp.test");
        assert_eq!(
            parsed.scoped[0].servers,
            vec!["10.0.0.53:53".parse::<SocketAddr>().unwrap()]
        );
        let resolv = "nameserver 1.1.1.1\nnameserver 2001:db8::53\n";
        let parsed = parse_resolv_conf(resolv);
        assert_eq!(parsed.default.len(), 2);
    }

    #[tokio::test]
    async fn resolve_record_carries_cname_ttl_rcode_and_cache() {
        let server = spawn_cname_dns_server().await;
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![udp_server("scripted", server.addr)],
            cache: true,
            cache_ttl_seconds: 300,
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        let first = runtime
            .resolve_record("alias.test", 1, None, false)
            .await
            .unwrap();
        assert_eq!(first.rcode, 0);
        assert_eq!(first.addresses, vec!["10.0.0.8".to_owned()]);
        assert_eq!(first.cname_chain, vec!["edge.test".to_owned()]);
        assert_eq!(first.ttl_seconds, 42);
        assert!(!first.cached);
        let server_queries = server.queries.load(Ordering::SeqCst);
        let second = runtime
            .resolve_record("alias.test", 1, None, false)
            .await
            .unwrap();
        assert!(second.cached);
        assert_eq!(second.addresses, vec!["10.0.0.8".to_owned()]);
        assert!(second.ttl_seconds <= 42);
        assert_eq!(server.queries.load(Ordering::SeqCst), server_queries);

        let missing = runtime
            .resolve_record("missing.test", 1, None, false)
            .await
            .unwrap();
        assert_eq!(missing.rcode, 3);
        assert!(missing.addresses.is_empty());

        let mut v6_disabled = runtime.config();
        v6_disabled.ipv6 = false;
        let runtime_v4 = DnsRuntime::new(v6_disabled);
        let nodata = runtime_v4
            .resolve_record("v6.test", 28, None, false)
            .await
            .unwrap();
        assert_eq!(nodata.rcode, 0);
        assert!(nodata.addresses.is_empty());
    }

    #[tokio::test]
    async fn forward_raw_supports_udp_tcp_and_rejects_spoofed_ids() {
        let udp = spawn_raw_udp_server(false).await;
        let config = DnsConfig {
            default_route: DnsRoute::System,
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        let query = encode_query(0x3344, "raw.example.test", 65).unwrap();
        let response = runtime
            .forward_raw(&query, "raw.example.test", Some(udp.addr), false)
            .await
            .unwrap();
        assert_eq!(&response[0..2], &[0x33, 0x44]);
        assert_eq!(udp.queries.load(Ordering::SeqCst), 1);

        let wrong = spawn_raw_udp_server(true).await;
        let error = runtime
            .forward_raw(&query, "raw.example.test", Some(wrong.addr), false)
            .await
            .unwrap_err();
        assert_eq!(error.code, "dns_protocol_error");

        let tcp = spawn_raw_tcp_server().await;
        let response = runtime
            .forward_raw(&query, "raw.example.test", Some(tcp.addr), true)
            .await
            .unwrap();
        assert_eq!(&response[0..2], &[0x33, 0x44]);
        assert_eq!(tcp.queries.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn loop_safe_server_resolution_handles_literals_and_localhost() {
        assert_eq!(
            resolve_host_loop_safe("223.5.5.5", &[]).await.unwrap(),
            vec!["223.5.5.5".parse::<IpAddr>().unwrap()]
        );
        let local = resolve_host_loop_safe("localhost", &[]).await.unwrap();
        assert!(local.contains(&"127.0.0.1".parse::<IpAddr>().unwrap()));
    }

    #[tokio::test]
    async fn system_route_uses_upstream_hint_and_local_domains_are_detected() {
        let server = spawn_cname_dns_server().await;
        let mut config = DnsConfig {
            default_route: DnsRoute::System,
            ..DnsConfig::default()
        };
        config
            .hosts
            .insert("hosts.test".to_owned(), vec!["10.7.7.7".to_owned()]);
        config.split.push(crate::config::DnsSplitRule {
            suffix: "corp.test".to_owned(),
            server_id: "scripted".to_owned(),
        });
        let runtime = DnsRuntime::new(config);
        assert!(runtime.is_local_domain("hosts.test"));
        assert!(runtime.is_local_domain("api.corp.test"));
        assert!(runtime.is_local_domain("printer.local"));
        assert!(!runtime.is_local_domain("example.com"));
        let answer = runtime
            .resolve_record("hint.example.test", 1, Some(server.addr), false)
            .await
            .unwrap();
        assert_eq!(answer.addresses, vec!["127.0.0.1".to_owned()]);
        assert!(answer.source.starts_with("system-upstream"));
        assert_eq!(server.queries.load(Ordering::SeqCst), 1);
        let hosts = runtime
            .resolve_record("hosts.test", 1, Some(server.addr), false)
            .await
            .unwrap();
        assert_eq!(hosts.addresses, vec!["10.7.7.7".to_owned()]);
        assert_eq!(hosts.source, "hosts");
        assert_eq!(server.queries.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn preserved_split_dns_uses_third_party_resolvers_and_never_public_config() {
        let public = spawn_dns_server(vec!["203.0.113.9".parse().unwrap()], 0).await;
        let internal = spawn_dns_server(vec!["10.1.2.3".parse().unwrap()], 0).await;
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![DnsServer {
                id: "public".to_owned(),
                name: "public".to_owned(),
                protocol: DnsServerProtocol::Udp,
                address: public.addr.to_string(),
                via: None,
            }],
            // A MuxLayer split rule for the same suffix must be superseded by
            // the third-party resolver during coexistence.
            split: vec![crate::config::DnsSplitRule {
                suffix: "corp.test".to_owned(),
                server_id: "public".to_owned(),
            }],
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        let preserved = vec![crate::network_inventory::PreservedDnsSuffix {
            suffix: "corp.test".to_owned(),
            servers: vec![internal.addr.to_string()],
            interface: Some("utun6".to_owned()),
        }];
        assert!(runtime.set_coexistence_dns(&preserved, &[public.addr.to_string()]));
        assert!(!runtime.set_coexistence_dns(&preserved, &[public.addr.to_string()]));
        assert!(runtime.is_local_domain("api.corp.test"));
        assert!(runtime.is_local_domain("printer.lan"));
        assert!(runtime.is_local_domain("singlelabel"));

        let answer = runtime
            .resolve_record("api.corp.test", 1, None, false)
            .await
            .unwrap();
        assert_eq!(answer.addresses, vec!["10.1.2.3".to_owned()]);
        assert!(answer.source.starts_with("preserved:"));
        assert!(internal.queries.load(Ordering::SeqCst) >= 1);
        assert_eq!(public.queries.load(Ordering::SeqCst), 0);

        let lookup = runtime.lookup("printer.lan").await.unwrap();
        assert_eq!(lookup.addresses, vec!["203.0.113.9".to_owned()]);
        let public_before = public.queries.load(Ordering::SeqCst);
        assert!(public_before >= 1);

        // Queries to a public domain still use the configured server.
        let public_answer = runtime.lookup("example.com").await.unwrap();
        assert_eq!(public_answer.addresses, vec!["203.0.113.9".to_owned()]);
        assert!(public.queries.load(Ordering::SeqCst) > public_before);

        runtime.clear_coexistence_dns();
        assert!(!runtime.has_coexistence_dns());
        assert!(!runtime.is_local_domain("printer.lan"));
    }

    #[tokio::test]
    async fn preserved_dns_fails_closed_when_no_resolver_is_available() {
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![DnsServer {
                id: "public".to_owned(),
                name: "public".to_owned(),
                protocol: DnsServerProtocol::Udp,
                address: "192.0.2.53".to_owned(),
                via: None,
            }],
            ..DnsConfig::default()
        };
        let runtime = DnsRuntime::new(config);
        runtime.set_coexistence_dns(
            &[crate::network_inventory::PreservedDnsSuffix {
                suffix: "corp.test".to_owned(),
                servers: Vec::new(),
                interface: Some("utun6".to_owned()),
            }],
            &[],
        );
        let error = runtime
            .resolve_record("api.corp.test", 1, None, false)
            .await
            .unwrap_err();
        assert_eq!(error.code, "dns_preserved_resolver_unavailable");
    }
    #[tokio::test]
    async fn system_empty_servers_uses_captured_physical_resolver_across_paths() {
        let server = spawn_dns_server(vec!["10.0.0.7".parse().unwrap()], 0).await;
        let config = DnsConfig {
            default_route: DnsRoute::System,
            servers: Vec::new(),
            cache: false,
            ..DnsConfig::default()
        };
        assert!(
            config.validate().is_empty(),
            "system DNS with empty servers must be accepted"
        );
        let runtime = DnsRuntime::new(config);
        assert!(runtime.set_coexistence_dns(&[], &[server.addr.to_string()]));
        // Simulates TUN takeover: scutil only listed MuxLayer's virtual resolver,
        // which is filtered out, while the captured physical resolver remains.
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));

        let record = runtime
            .resolve_record("baidu.com", 1, None, false)
            .await
            .unwrap();
        assert_eq!(record.addresses, vec!["10.0.0.7".to_owned()]);
        assert!(record.source.starts_with("system:"));
        assert!(server.queries.load(Ordering::SeqCst) >= 1);

        let lookup = runtime.lookup("www.baidu.com").await.unwrap();
        assert_eq!(lookup.addresses, vec!["10.0.0.7".to_owned()]);
        assert!(lookup.source.starts_with("system"));

        let raw = spawn_raw_udp_server(false).await;
        assert!(runtime.set_coexistence_dns(&[], &[raw.addr.to_string()]));
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));
        let query = encode_query(0x3344, "raw.example.test", 65).unwrap();
        let response = runtime
            .forward_raw(&query, "raw.example.test", None, false)
            .await
            .unwrap();
        assert_eq!(&response[0..2], &[0x33, 0x44]);
        assert!(raw.queries.load(Ordering::SeqCst) >= 1);

        // Stopping TUN clears the captured snapshot and the cached live view,
        // so the next lookup re-reads the restored system resolvers.
        runtime.clear_coexistence_dns();
        assert!(runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none());
    }

    #[tokio::test]
    async fn system_route_uses_system_resolvers_not_configured_servers() {
        let configured = spawn_dns_server(vec!["10.0.0.9".parse().unwrap()], 0).await;
        let system = spawn_dns_server(vec!["10.0.0.8".parse().unwrap()], 0).await;
        let config = DnsConfig {
            default_route: DnsRoute::System,
            servers: vec![udp_server("configured", configured.addr)],
            split: vec![crate::config::DnsSplitRule {
                suffix: "corp.test".to_owned(),
                server_id: "configured".to_owned(),
            }],
            cache: false,
            ..DnsConfig::default()
        };
        assert!(config.validate().is_empty());
        let runtime = DnsRuntime::new(config);
        runtime.set_coexistence_dns(&[], &[system.addr.to_string()]);
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));

        let public = runtime
            .resolve_record("www.example.com", 1, None, false)
            .await
            .unwrap();
        assert_eq!(public.addresses, vec!["10.0.0.8".to_owned()]);
        assert_eq!(configured.queries.load(Ordering::SeqCst), 0);

        let split = runtime
            .resolve_record("api.corp.test", 1, None, false)
            .await
            .unwrap();
        assert_eq!(split.addresses, vec!["10.0.0.9".to_owned()]);
        assert!(configured.queries.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn system_dns_fails_closed_without_physical_resolver_and_never_uses_self() {
        let runtime = DnsRuntime::new(DnsConfig {
            default_route: DnsRoute::System,
            servers: Vec::new(),
            cache: false,
            ..DnsConfig::default()
        });
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));
        let error = runtime
            .resolve_record("example.com", 1, None, false)
            .await
            .unwrap_err();
        assert_eq!(error.code, "dns_no_server");

        // Even if a snapshot carries MuxLayer's own virtual endpoints, they
        // must never become an external upstream.
        let virtual_servers = vec![
            SocketAddr::new(IpAddr::V4(muxlayer_native_tun::config::TUN_IPV4_DNS), 53).to_string(),
            SocketAddr::new(IpAddr::V6(muxlayer_native_tun::config::TUN_IPV6_DNS), 53).to_string(),
        ];
        let _ = runtime.set_coexistence_dns(&[], &virtual_servers);
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));
        let error = runtime
            .resolve_record("example.com", 1, None, false)
            .await
            .unwrap_err();
        assert_eq!(error.code, "dns_no_server");
    }

    #[tokio::test]
    async fn virtual_tun_dns_is_rejected_as_configured_upstream() {
        let config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![udp_server(
                "self",
                SocketAddr::new(IpAddr::V4(muxlayer_native_tun::config::TUN_IPV4_DNS), 53),
            )],
            leak_policy: DnsLeakPolicy::FailClosed,
            ..DnsConfig::default()
        };
        assert!(config
            .validate()
            .iter()
            .any(|issue| issue.code == "dns_server_self_loop"));
        let runtime = DnsRuntime::new(config);
        let error = runtime.lookup("example.com").await.unwrap_err();
        assert_eq!(error.code, "dns_server_self_loop");
    }

    #[tokio::test]
    async fn scoped_resolver_and_dynamic_physical_fallback_updates_apply() {
        let default_server = spawn_dns_server(vec!["10.0.0.1".parse().unwrap()], 0).await;
        let corp_server = spawn_dns_server(vec!["10.0.0.2".parse().unwrap()], 0).await;
        let updated_server = spawn_dns_server(vec!["10.0.0.3".parse().unwrap()], 0).await;
        let runtime = DnsRuntime::new(DnsConfig {
            default_route: DnsRoute::System,
            servers: Vec::new(),
            cache: false,
            ..DnsConfig::default()
        });
        runtime.set_coexistence_dns(&[], &[default_server.addr.to_string()]);
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
            Instant::now(),
            SystemDnsResolvers {
                default: vec![default_server.addr],
                scoped: vec![ScopedSystemResolver {
                    domain: "corp.example".to_owned(),
                    servers: vec![corp_server.addr],
                }],
            },
        ));
        let corp = runtime
            .resolve_record("api.corp.example", 1, None, false)
            .await
            .unwrap();
        assert_eq!(corp.addresses, vec!["10.0.0.2".to_owned()]);
        assert!(corp.source.starts_with("system:"));
        let public = runtime
            .resolve_record("www.example.com", 1, None, false)
            .await
            .unwrap();
        assert_eq!(public.addresses, vec!["10.0.0.1".to_owned()]);

        // Network change while TUN hides the live resolver: the new physical
        // snapshot must become effective and the stale cache must be cleared.
        assert!(runtime.set_coexistence_dns(&[], &[updated_server.addr.to_string()]));
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));
        let changed = runtime
            .resolve_record("www.example.com", 1, None, false)
            .await
            .unwrap();
        assert_eq!(changed.addresses, vec!["10.0.0.3".to_owned()]);
    }

    #[test]
    fn parse_scutil_dns_never_returns_virtual_tun_resolver_as_upstream() {
        let only_virtual = "DNS configuration\n\nresolver #1\n  nameserver[0] : 172.19.0.2\n  flags    : Supplemental\n\nresolver #2\n  nameserver[0] : 172.19.0.2\n  nameserver[1] : fdfe:dcba:9876::2\n";
        assert!(parse_scutil_dns(only_virtual).default.is_empty());
        let mixed = "DNS configuration\n\nresolver #1\n  nameserver[0] : 172.19.0.2\n  flags    : Supplemental\n\nresolver #2\n  nameserver[0] : 223.5.5.5\n  nameserver[1] : 119.29.29.29\n";
        assert_eq!(
            parse_scutil_dns(mixed).default,
            vec![
                "223.5.5.5:53".parse::<SocketAddr>().unwrap(),
                "119.29.29.29:53".parse::<SocketAddr>().unwrap()
            ]
        );
    }
    #[tokio::test]
    async fn dns_ingress_system_empty_servers_route_outcome_matrix() {
        use meshvia_gateway::dns_ingress::{AmbiguousDomainPolicy, GatewayDnsConfig};
        use meshvia_gateway::inbound::{DnsRecordResult, HostResolver};
        use meshvia_gateway::policy::{
            GatewayMode, GatewayRuleConfig, GatewayRuleKind, RuleTarget,
        };
        use meshvia_gateway::proxy::ProxyTarget;
        use meshvia_gateway::runtime::{
            GatewayConfig, GatewayOptions, GatewayOutboundConfig, GatewayOutboundKind,
            GatewayRuntime, SecretResolver,
        };
        use meshvia_gateway::snapshot::ProxyEndpoint;
        use meshvia_gateway::transparent::{
            decode_datagram_frame, encode_datagram_frame, read_json_line, TransparentDecisionKind,
            TransparentFlowReply, TransparentIdentity,
        };
        use meshvia_types::{ErrorCode, MeshError};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use zeroize::Zeroizing;

        struct NoSecrets;
        #[async_trait::async_trait]
        impl SecretResolver for NoSecrets {
            async fn resolve(&self, _reference: &str) -> Result<Zeroizing<String>, MeshError> {
                Err(MeshError::with_context(
                    ErrorCode::SecretStoreFailed,
                    "no secrets in test",
                ))
            }
        }

        struct Adapter(Arc<DnsRuntime>);
        fn map_error(error: NetworkError) -> MeshError {
            MeshError::with_context(ErrorCode::DnsResolutionFailed, error.message)
        }
        #[async_trait::async_trait]
        impl HostResolver for Adapter {
            async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, MeshError> {
                let result = self.0.lookup(host).await.map_err(map_error)?;
                Ok(result
                    .addresses
                    .iter()
                    .filter_map(|value| value.parse::<IpAddr>().ok())
                    .collect())
            }
            async fn resolve_dns(
                &self,
                host: &str,
                qtype: u16,
                upstream_hint: Option<SocketAddr>,
                prefer_tcp: bool,
            ) -> Result<DnsRecordResult, MeshError> {
                let answer = self
                    .0
                    .resolve_record(host, qtype, upstream_hint, prefer_tcp)
                    .await
                    .map_err(map_error)?;
                Ok(DnsRecordResult {
                    rcode: answer.rcode,
                    addresses: answer
                        .addresses
                        .iter()
                        .filter_map(|value| value.parse::<IpAddr>().ok())
                        .collect(),
                    cname_chain: answer.cname_chain,
                    ttl_seconds: answer.ttl_seconds,
                    cached: answer.cached,
                })
            }
            async fn forward_dns(
                &self,
                query: &[u8],
                host: &str,
                upstream_hint: Option<SocketAddr>,
                prefer_tcp: bool,
            ) -> Result<Vec<u8>, MeshError> {
                self.0
                    .forward_raw(query, host, upstream_hint, prefer_tcp)
                    .await
                    .map_err(map_error)
            }
            fn is_local_domain(&self, host: &str) -> bool {
                self.0.is_local_domain(host)
            }
        }

        let physical = spawn_dns_server(vec!["10.0.0.7".parse().unwrap()], 0).await;
        let dns_runtime = DnsRuntime::new(DnsConfig {
            default_route: DnsRoute::System,
            servers: Vec::new(),
            cache: false,
            ..DnsConfig::default()
        });
        dns_runtime.set_coexistence_dns(&[], &[physical.addr.to_string()]);
        // Native TUN active: live scutil only exposes the filtered virtual resolver.
        *dns_runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));

        let mut outbound = GatewayOutboundConfig {
            id: String::new(),
            label: "test proxy".to_owned(),
            kind: GatewayOutboundKind::HttpConnect,
            endpoint: ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port: 9,
            },
            method: None,
            secret_reference: None,
            server_name: None,
            tls_insecure: false,
            enabled: true,
            subscription_id: None,
        };
        outbound.id = outbound.derived_id().unwrap().to_string();

        let cases: Vec<(&str, Option<RuleTarget>, u8, &str, bool)> = vec![
            ("default_direct", None, 0, "direct_resolve", true),
            (
                "explicit_direct",
                Some(RuleTarget::Direct),
                0,
                "direct_resolve",
                true,
            ),
            (
                "proxy",
                Some(RuleTarget::Outbound {
                    id: outbound.id.clone(),
                }),
                0,
                "proxy_local_resolve",
                true,
            ),
            ("reject", Some(RuleTarget::Reject), 5, "rejected", false),
        ];
        for (name, rule_target, expected_rcode, expected_path, resolves) in cases {
            let runtime = GatewayRuntime::new(Arc::new(NoSecrets), GatewayOptions::default());
            runtime.set_host_resolver(Arc::new(Adapter(dns_runtime.clone())));
            runtime.set_dns_config(GatewayDnsConfig {
                ingress_enabled: true,
                fake_ip: false,
                fake_ip_ttl_seconds: 60,
                ipv4: true,
                ipv6: true,
                ambiguous_policy: AmbiguousDomainPolicy::FailClosed,
            });
            let rules = rule_target
                .map(|target| GatewayRuleConfig {
                    id: format!("rule_{name}"),
                    kind: GatewayRuleKind::Domain,
                    value: "baidu.com".to_owned(),
                    target,
                    no_resolve: false,
                })
                .into_iter()
                .collect();
            runtime
                .apply(GatewayConfig {
                    enabled: true,
                    mode: GatewayMode::Rule,
                    rules,
                    default_target: RuleTarget::Direct,
                    outbounds: if name == "proxy" {
                        vec![outbound.clone()]
                    } else {
                        Vec::new()
                    },
                    ..GatewayConfig::default()
                })
                .await
                .unwrap();

            let identity = TransparentIdentity {
                app_keys: vec!["bundle:com.example.app".to_owned()],
                process_names: Vec::new(),
                app_label: None,
                process_pid: None,
                executable_path: None,
            };
            let target = ProxyTarget::new("172.19.0.2", 53).unwrap();
            let (mut client, server_stream) = tokio::io::duplex(64 * 1024);
            let rt = runtime.clone();
            let ident = identity.clone();
            let server_target = target.clone();
            let task = tokio::spawn(async move {
                rt.serve_transparent_udp(server_stream, server_target, ident)
                    .await
            });
            let line = tokio::time::timeout(Duration::from_secs(3), read_json_line(&mut client))
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let reply: TransparentFlowReply = serde_json::from_slice(&line).unwrap();
            assert!(
                reply.ok && reply.decision == TransparentDecisionKind::Tunnel,
                "{name}: DNS ingress must be tunnelled: {reply:?}"
            );
            let query = encode_query(0x1234, "baidu.com", 1).unwrap();
            let frame = encode_datagram_frame(&target, &query).unwrap();
            client.write_all(&frame).await.unwrap();
            client.flush().await.unwrap();
            let mut length = [0u8; 4];
            tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut length))
                .await
                .unwrap()
                .unwrap();
            let body_len = u32::from_be_bytes(length) as usize;
            let mut body = vec![0u8; body_len];
            client.read_exact(&mut body).await.unwrap();
            let (_endpoint, payload) = decode_datagram_frame(&body).unwrap();
            drop(client);
            let _ = tokio::time::timeout(Duration::from_secs(3), task).await;

            let parsed = parse_response(&payload, 0x1234).unwrap();
            assert_eq!(
                parsed.rcode, expected_rcode,
                "{name}: unexpected DNS rcode for system empty servers"
            );
            assert_eq!(
                runtime.dns_recent_decisions()[0].path,
                expected_path,
                "{name}: unexpected DNS route path"
            );
            if resolves {
                assert_eq!(
                    parsed.addresses,
                    vec!["10.0.0.7".parse::<IpAddr>().unwrap()],
                    "{name}: expected captured physical resolver answer"
                );
            } else {
                assert!(parsed.addresses.is_empty());
            }
        }
        assert!(
            physical.queries.load(Ordering::SeqCst) >= 3,
            "direct/proxy/default cases must each resolve through captured physical DNS"
        );
    }
    #[tokio::test]
    async fn network_change_invalidates_resolver_and_answer_cache() {
        let first = spawn_dns_server(vec!["10.0.0.1".parse().unwrap()], 0).await;
        let second = spawn_dns_server(vec!["10.0.0.2".parse().unwrap()], 0).await;
        let runtime = DnsRuntime::new(DnsConfig {
            default_route: DnsRoute::System,
            servers: Vec::new(),
            cache: true,
            ..DnsConfig::default()
        });
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
            Instant::now(),
            SystemDnsResolvers {
                default: vec![first.addr],
                scoped: Vec::new(),
            },
        ));
        let before = runtime
            .resolve_record("www.example.com", 1, None, false)
            .await
            .unwrap();
        assert_eq!(before.addresses, vec!["10.0.0.1".to_owned()]);
        assert!(runtime.cache_len() > 0);

        // Simulate an upstream network change: new live snapshot and event.
        runtime.handle_network_change();
        assert_eq!(runtime.cache_len(), 0);
        assert!(runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none());
        *runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
            Instant::now(),
            SystemDnsResolvers {
                default: vec![second.addr],
                scoped: Vec::new(),
            },
        ));
        let after = runtime
            .resolve_record("www.example.com", 1, None, false)
            .await
            .unwrap();
        assert_eq!(after.addresses, vec!["10.0.0.2".to_owned()]);
        assert!(!after.cached);
    }
    struct TlsTestAuthority {
        ca_der: rustls::pki_types::CertificateDer<'static>,
        key: rcgen::KeyPair,
    }

    impl TlsTestAuthority {
        fn generate() -> Self {
            let key = rcgen::KeyPair::generate().expect("CA key");
            let mut params = rcgen::CertificateParams::new(Vec::new()).expect("CA params");
            let mut name = rcgen::DistinguishedName::new();
            name.push(rcgen::DnType::CommonName, "MuxLayer DNS Test CA");
            params.distinguished_name = name;
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            params.key_usages = vec![
                rcgen::KeyUsagePurpose::KeyCertSign,
                rcgen::KeyUsagePurpose::CrlSign,
            ];
            params.not_before = rcgen::date_time_ymd(2024, 1, 1);
            params.not_after = rcgen::date_time_ymd(2036, 1, 1);
            let certificate = params.self_signed(&key).expect("self-signed CA");
            Self {
                ca_der: certificate.der().clone(),
                key,
            }
        }

        fn server_config(&self, host: &str) -> Arc<rustls::ServerConfig> {
            let key = rcgen::KeyPair::generate().expect("leaf key");
            let mut params =
                rcgen::CertificateParams::new(vec![host.to_owned()]).expect("leaf params");
            let mut name = rcgen::DistinguishedName::new();
            name.push(rcgen::DnType::CommonName, host);
            params.distinguished_name = name;
            params.is_ca = rcgen::IsCa::ExplicitNoCa;
            params.key_usages = vec![
                rcgen::KeyUsagePurpose::DigitalSignature,
                rcgen::KeyUsagePurpose::KeyEncipherment,
            ];
            params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
            params.not_before = rcgen::date_time_ymd(2024, 1, 1);
            params.not_after = rcgen::date_time_ymd(2036, 1, 1);
            let issuer = rcgen::Issuer::from_ca_cert_der(&self.ca_der, &self.key).expect("issuer");
            let leaf = params.signed_by(&key, &issuer).expect("leaf");
            let chain = vec![leaf.der().clone(), self.ca_der.clone()];
            let private = rustls::pki_types::PrivateKeyDer::Pkcs8(
                rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()),
            );
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            Arc::new(
                rustls::ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .expect("tls versions")
                    .with_no_client_auth()
                    .with_single_cert(chain, private)
                    .expect("server config"),
            )
        }
    }

    fn build_test_dns_response(query: &[u8]) -> Option<Vec<u8>> {
        let (qname, _qtype, question_end) = parse_question_parts(query)?;
        let mut response = Vec::new();
        response.extend_from_slice(&query[0..2]);
        response.extend_from_slice(&0x8180u16.to_be_bytes());
        response.extend_from_slice(&1u16.to_be_bytes());
        response.extend_from_slice(&1u16.to_be_bytes());
        response.extend_from_slice(&0u16.to_be_bytes());
        response.extend_from_slice(&0u16.to_be_bytes());
        response.extend_from_slice(&query[12..question_end]);
        response.extend_from_slice(&test_answer_record(&qname, 1, 30, &[10, 9, 9, 9]));
        Some(response)
    }

    struct TestTlsServer {
        addr: SocketAddr,
        cancel: tokio_util::sync::CancellationToken,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for TestTlsServer {
        fn drop(&mut self) {
            self.cancel.cancel();
            self.task.abort();
        }
    }

    async fn spawn_dot_server(host: &str, authority: &TlsTestAuthority) -> TestTlsServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(authority.server_config(host));
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    _ = token.cancelled() => break,
                    result = listener.accept() => result,
                };
                let Ok((stream, _)) = accepted else { break };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(stream).await else {
                        return;
                    };
                    loop {
                        let mut len = [0u8; 2];
                        if tls.read_exact(&mut len).await.is_err() {
                            break;
                        }
                        let length = u16::from_be_bytes(len) as usize;
                        if length == 0 || length > MAX_DNS_MESSAGE {
                            break;
                        }
                        let mut query = vec![0u8; length];
                        if tls.read_exact(&mut query).await.is_err() {
                            break;
                        }
                        let Some(response) = build_test_dns_response(&query) else {
                            break;
                        };
                        if tls
                            .write_all(&(response.len() as u16).to_be_bytes())
                            .await
                            .is_err()
                        {
                            break;
                        }
                        if tls.write_all(&response).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        TestTlsServer { addr, cancel, task }
    }

    async fn spawn_doh_server(host: &str, authority: &TlsTestAuthority) -> TestTlsServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(authority.server_config(host));
        let cancel = tokio_util::sync::CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    _ = token.cancelled() => break,
                    result = listener.accept() => result,
                };
                let Ok((stream, _)) = accepted else { break };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(stream).await else {
                        return;
                    };
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
                        if tls.read_exact(&mut byte).await.is_err() {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&head);
                    let mut content_length = 0usize;
                    for line in text.lines() {
                        if let Some(value) = line.strip_prefix("content-length:") {
                            content_length = value.trim().parse().unwrap_or(0);
                        }
                    }
                    if content_length == 0 || content_length > MAX_DNS_MESSAGE {
                        return;
                    }
                    let mut query = vec![0u8; content_length];
                    if tls.read_exact(&mut query).await.is_err() {
                        return;
                    }
                    let Some(response) = build_test_dns_response(&query) else {
                        return;
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        response.len()
                    );
                    if tls.write_all(header.as_bytes()).await.is_err() {
                        return;
                    }
                    if tls.write_all(&response).await.is_err() {
                        return;
                    }
                    let _ = tls.shutdown().await;
                });
            }
        });
        TestTlsServer { addr, cancel, task }
    }

    #[tokio::test]
    async fn doh_and_dot_resolve_locally_and_use_captured_physical_fallback() {
        let authority = TlsTestAuthority::generate();
        install_test_tls_root(authority.ca_der.to_vec());
        let fallback_dns = spawn_dns_server(vec!["127.0.0.1".parse().unwrap()], 0).await;
        let doh = spawn_doh_server("doh.test", &authority).await;
        let dot = spawn_dot_server("dot.test", &authority).await;

        let doh_runtime = DnsRuntime::new(DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![DnsServer {
                id: "doh".to_owned(),
                name: "doh".to_owned(),
                protocol: DnsServerProtocol::Doh,
                address: format!("https://doh.test:{}/dns-query", doh.addr.port()),
                via: None,
            }],
            cache: false,
            ipv6: false,
            ..DnsConfig::default()
        });
        assert!(doh_runtime.config().validate().is_empty());
        doh_runtime.set_coexistence_dns(&[], &[fallback_dns.addr.to_string()]);
        *doh_runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));
        let answer = doh_runtime
            .resolve_record("www.doh.test", 1, None, false)
            .await
            .unwrap();
        assert_eq!(answer.addresses, vec!["10.9.9.9".to_owned()]);
        assert!(answer.source.contains("doh"));

        let dot_runtime = DnsRuntime::new(DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![DnsServer {
                id: "dot".to_owned(),
                name: "dot".to_owned(),
                protocol: DnsServerProtocol::Dot,
                address: format!("dot.test:{}", dot.addr.port()),
                via: None,
            }],
            cache: false,
            ipv6: false,
            ..DnsConfig::default()
        });
        assert!(dot_runtime.config().validate().is_empty());
        dot_runtime.set_coexistence_dns(&[], &[fallback_dns.addr.to_string()]);
        *dot_runtime
            .system_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), SystemDnsResolvers::default()));
        let answer = dot_runtime
            .resolve_record("www.dot.test", 1, None, false)
            .await
            .unwrap();
        assert_eq!(answer.addresses, vec!["10.9.9.9".to_owned()]);
        assert!(answer.source.contains("dot"));
        assert!(fallback_dns.queries.load(Ordering::SeqCst) >= 2);
    }
}
