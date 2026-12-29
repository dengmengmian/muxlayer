//! Transparent DNS ingress: answers port-53 UDP/TCP flows intercepted by the
//! macOS transparent proxy extension, records bounded domain evidence and
//! applies the same unified routing policy as connection flows.
//!
//! The ingress never calls the system resolver through mDNSResponder: System
//! route queries use the original upstream server (or the resolver's loop-safe
//! system nameserver list), so the gateway cannot recurse into itself.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::dns_wire::{
    build_error_response, build_question_response, parse_query, validate_response, DnsQuestion,
    DnsRecord,
};
use crate::domain::{
    normalize_domain, Attribution, DomainEvidenceSource, DomainEvidenceStore, FakeIpPool,
};
use crate::inbound::{IngressRouter, RouteFailureKind};
use crate::proxy::ProxyTarget;
use crate::transparent::TransparentIdentity;
use crate::transparent::TransparentIngress;
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

const RECENT_LIMIT: usize = 64;
const MAX_FAKE_ENTRIES: usize = 4096;
const MAX_EVIDENCE_ENTRIES: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AmbiguousDomainPolicy {
    /// Shared-IP ambiguity with conflicting routes fails closed.
    #[default]
    FailClosed,
    /// Explicit user decision: evaluate only app/IP/default rules on the IP.
    UseDefaultRules,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayDnsConfig {
    pub ingress_enabled: bool,
    pub fake_ip: bool,
    pub fake_ip_ttl_seconds: u32,
    pub ipv4: bool,
    pub ipv6: bool,
    pub ambiguous_policy: AmbiguousDomainPolicy,
}

impl Default for GatewayDnsConfig {
    fn default() -> Self {
        Self {
            ingress_enabled: false,
            fake_ip: false,
            fake_ip_ttl_seconds: 60,
            ipv4: true,
            ipv6: true,
            ambiguous_policy: AmbiguousDomainPolicy::FailClosed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DnsIngressStatsView {
    pub queries: u64,
    pub fake_answers: u64,
    pub direct_answers: u64,
    pub forwarded: u64,
    pub rejected: u64,
    pub failures: u64,
    pub fake_entries: usize,
    pub evidence_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsDecisionView {
    pub at_ms: u64,
    pub domain: String,
    pub qtype: u16,
    pub app_key: Option<String>,
    pub rule_id: Option<String>,
    pub rule_label: Option<String>,
    pub outbound_label: Option<String>,
    pub outbound_kind: Option<String>,
    pub path: String,
    pub rcode: u8,
    pub cached: bool,
    pub duration_ms: u64,
}

pub struct DnsIngressState {
    config: RwLock<GatewayDnsConfig>,
    stopping: AtomicBool,
    fake: StdMutex<FakeIpPool>,
    evidence: StdMutex<DomainEvidenceStore>,
    persist_path: StdMutex<Option<PathBuf>>,
    queries: AtomicU64,
    fake_answers: AtomicU64,
    direct_answers: AtomicU64,
    forwarded: AtomicU64,
    rejected: AtomicU64,
    failures: AtomicU64,
    recent: StdMutex<VecDeque<DnsDecisionView>>,
}

impl Default for DnsIngressState {
    fn default() -> Self {
        Self {
            config: RwLock::new(GatewayDnsConfig::default()),
            stopping: AtomicBool::new(false),
            fake: StdMutex::new(FakeIpPool::new(MAX_FAKE_ENTRIES)),
            evidence: StdMutex::new(DomainEvidenceStore::new(MAX_EVIDENCE_ENTRIES)),
            persist_path: StdMutex::new(None),
            queries: AtomicU64::new(0),
            fake_answers: AtomicU64::new(0),
            direct_answers: AtomicU64::new(0),
            forwarded: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            recent: StdMutex::new(VecDeque::new()),
        }
    }
}

impl DnsIngressState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn config(&self) -> GatewayDnsConfig {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_config(&self, config: GatewayDnsConfig) {
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
    }

    pub fn set_persist_path(&self, path: Option<PathBuf>) {
        let mut destination = self
            .persist_path
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *destination = path;
        if let Some(path) = destination.as_ref() {
            match std::fs::read_to_string(path) {
                Ok(json) => {
                    let mut fake = self
                        .fake
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let _loaded = fake.load_json(&json, now_ms());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    eprintln!("[dns-ingress] failed to read {}: {error}", path.display());
                }
            }
        }
    }

    pub fn save_state(&self) {
        use std::io::Write;
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

        // Capture and publish in the same order. An older writer must never
        // resurrect mappings after a stop has persisted their quarantine.
        let destination = self
            .persist_path
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(path) = destination.as_ref() else {
            return;
        };
        let json = {
            let mut fake = self
                .fake
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            fake.save_json(now_ms())
        };
        let temp = path.with_extension(format!(
            "json.tmp-{}-{}-{}",
            std::process::id(),
            now_ms(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let write = || -> std::io::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp)?;
            let result = file.write_all(json.as_bytes());
            drop(file);
            let result = result.and_then(|()| std::fs::rename(&temp, path));
            if result.is_err() {
                if let Err(error) = std::fs::remove_file(&temp) {
                    eprintln!("[dns-ingress] failed to clean {}: {error}", temp.display());
                }
            }
            result
        };
        if let Err(error) = write() {
            eprintln!(
                "[dns-ingress] failed to persist {}: {error}",
                path.display()
            );
        }
    }

    /// Enter STOP_REQUESTED / STOP_NEW_MAPPINGS: no new Fake-IP mappings may
    /// be created once this flag is set.
    pub fn begin_stop(&self) {
        let _fake = self
            .fake
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.stopping.store(false, Ordering::SeqCst);
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub fn invalidate_for_stop(&self) {
        self.clear_on_network_change();
    }

    pub fn clear_on_network_change(&self) {
        let now = now_ms();
        self.fake
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear(now);
        self.evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.save_state();
    }

    pub fn stats(&self) -> DnsIngressStatsView {
        let now = now_ms();
        let fake_entries = self
            .fake
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len(now);
        let evidence_entries = self
            .evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len(now);
        DnsIngressStatsView {
            queries: self.queries.load(Ordering::Relaxed),
            fake_answers: self.fake_answers.load(Ordering::Relaxed),
            direct_answers: self.direct_answers.load(Ordering::Relaxed),
            forwarded: self.forwarded.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            failures: self.failures.load(Ordering::Relaxed),
            fake_entries,
            evidence_entries,
        }
    }

    pub fn recent_decisions(&self) -> Vec<DnsDecisionView> {
        self.recent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .rev()
            .cloned()
            .collect()
    }

    fn record_decision(&self, decision: DnsDecisionView) {
        let mut recent = self
            .recent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while recent.len() >= RECENT_LIMIT {
            recent.pop_front();
        }
        recent.push_back(decision);
    }

    fn allocate_fake(&self, domain: &str, ipv6: bool, ttl_seconds: u32) -> Option<IpAddr> {
        let now = now_ms();
        let address = {
            let mut fake = self
                .fake
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Checked while holding the pool lock; begin_stop takes the same
            // lock, so no mapping can be created once stopping is requested.
            if self.stopping.load(Ordering::SeqCst) {
                return None;
            }
            fake.allocate(domain, ipv6, ttl_seconds, now)
        };
        self.save_state();
        Some(address)
    }

    fn record_evidence(
        &self,
        domain: &str,
        real_ips: &[IpAddr],
        source: DomainEvidenceSource,
        ttl_seconds: u32,
        app_scope: Option<&str>,
    ) {
        self.evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .record(domain, real_ips, source, ttl_seconds, app_scope, now_ms());
    }

    pub(crate) fn lookup_fake(&self, address: IpAddr) -> Option<String> {
        self.fake
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .lookup(address, now_ms())
    }

    pub(crate) fn lookup_attribution(&self, ip: IpAddr, app_keys: &[String]) -> Attribution {
        self.evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .lookup(ip, app_keys, now_ms())
    }

    pub(crate) fn real_ips_for(&self, domain: &str) -> Vec<IpAddr> {
        self.evidence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .real_ips(domain, now_ms())
            .map(|(addresses, _)| addresses)
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub(crate) struct DnsIngressContext {
    pub state: Arc<DnsIngressState>,
    pub resolver: Arc<dyn crate::inbound::HostResolver>,
}

impl DnsIngressContext {
    pub fn new(
        state: Arc<DnsIngressState>,
        resolver: Arc<dyn crate::inbound::HostResolver>,
    ) -> Self {
        Self { state, resolver }
    }

    pub fn config(&self) -> GatewayDnsConfig {
        self.state.config()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AttributedTarget {
    pub target: ProxyTarget,
    pub domain: Option<String>,
    pub evidence: Option<DomainEvidenceSource>,
    pub resolved_ips: Vec<IpAddr>,
    pub dns_path: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum AttributionOutcome {
    Target(AttributedTarget),
    FailClosed { detail: &'static str },
}

/// Attribute one flow target using fake-IP mappings and bounded DNS evidence.
/// Ambiguous shared-IP evidence fails closed unless the operator explicitly
/// chose `UseDefaultRules`.
pub(crate) async fn attribute_target(
    ctx: &DnsIngressContext,
    router: &Arc<dyn IngressRouter>,
    target: &ProxyTarget,
    identity: &TransparentIdentity,
    _ingress: TransparentIngress,
) -> AttributionOutcome {
    if target.host.parse::<IpAddr>().is_err() {
        let domain = normalize_domain(&target.host);
        return AttributionOutcome::Target(AttributedTarget {
            target: target.clone(),
            domain: domain.clone(),
            evidence: Some(DomainEvidenceSource::FlowHostname),
            resolved_ips: Vec::new(),
            dns_path: Some("flow_hostname".to_owned()),
        });
    }
    let Ok(ip) = target.host.parse::<IpAddr>() else {
        return AttributionOutcome::Target(AttributedTarget {
            target: target.clone(),
            domain: None,
            evidence: None,
            resolved_ips: Vec::new(),
            dns_path: None,
        });
    };
    if FakeIpPool::is_fake_ip(ip) {
        if let Some(domain) = ctx.state.lookup_fake(ip) {
            let real = ctx.state.real_ips_for(&domain);
            if let Ok(effective) = ProxyTarget::new(domain.clone(), target.port) {
                return AttributionOutcome::Target(AttributedTarget {
                    target: effective,
                    domain: Some(domain),
                    evidence: Some(DomainEvidenceSource::FakeIp),
                    resolved_ips: real,
                    dns_path: Some("fake_ip".to_owned()),
                });
            }
        }
        if ctx.config().fake_ip || FakeIpPool::is_fake_ip(ip) {
            return AttributionOutcome::FailClosed {
                detail: "fake_ip_unmapped",
            };
        }
    }
    match ctx.state.lookup_attribution(ip, &identity.app_keys) {
        Attribution::Known { domain, source } => {
            if let Ok(effective) = ProxyTarget::new(domain.clone(), target.port) {
                return AttributionOutcome::Target(AttributedTarget {
                    target: effective,
                    domain: Some(domain),
                    evidence: Some(source),
                    resolved_ips: vec![ip],
                    dns_path: Some("dns_evidence".to_owned()),
                });
            }
        }
        Attribution::Ambiguous { domains } => {
            // Shared-IP attribution is ambiguous for both transparent-proxy
            // and TUN flows. It is safe to fall back to IP/default rules only
            // when every evidenced domain would route to the same outbound as
            // the raw IP target (with the same ingress identity); if any
            // domain could select a different (for example PROXY/REJECT)
            // outcome, fail closed instead of guessing.
            let ambiguous_policy = ctx.config().ambiguous_policy;
            let uniform = ambiguous_policy != AmbiguousDomainPolicy::UseDefaultRules
                && ambiguous_domains_route_uniformly(router, target, identity, &domains).await;
            if ambiguous_policy == AmbiguousDomainPolicy::UseDefaultRules || uniform {
                return AttributionOutcome::Target(AttributedTarget {
                    target: target.clone(),
                    domain: None,
                    evidence: Some(DomainEvidenceSource::Ambiguous),
                    resolved_ips: vec![ip],
                    dns_path: Some("ambiguous_default_rules".to_owned()),
                });
            }
            return AttributionOutcome::FailClosed {
                detail: "domain_ambiguous",
            };
        }
        Attribution::Unknown => {}
    }
    AttributionOutcome::Target(AttributedTarget {
        target: target.clone(),
        domain: None,
        evidence: Some(DomainEvidenceSource::Unknown),
        resolved_ips: vec![ip],
        dns_path: None,
    })
}

fn same_outbound_refs(
    left: &crate::connections::OutboundRef,
    right: &crate::connections::OutboundRef,
) -> bool {
    left.id == right.id && left.kind == right.kind && left.label == right.label
}

fn same_outbound(
    raw: &Result<crate::inbound::RouteDecision, crate::inbound::RouteFailure>,
    candidate: &Result<crate::inbound::RouteDecision, crate::inbound::RouteFailure>,
) -> bool {
    match (raw, candidate) {
        (Ok(left), Ok(right)) => same_outbound_refs(&left.outbound, &right.outbound),
        _ => false,
    }
}

async fn ambiguous_domains_route_uniformly(
    router: &Arc<dyn IngressRouter>,
    target: &ProxyTarget,
    identity: &TransparentIdentity,
    domains: &[String],
) -> bool {
    if domains.is_empty() {
        return false;
    }
    let paths: Vec<String> = identity.executable_path.clone().into_iter().collect();
    let raw = router
        .route_with_process(target, &identity.process_names, &paths)
        .await;
    if raw.is_err() {
        return false;
    }
    for domain in domains {
        let Ok(domain_target) = ProxyTarget::new(domain.clone(), target.port) else {
            return false;
        };
        let candidate = router
            .route_with_process(&domain_target, &identity.process_names, &paths)
            .await;
        if !same_outbound(&raw, &candidate) {
            return false;
        }
    }
    true
}

fn app_scope(identity: &TransparentIdentity) -> Option<String> {
    let key = identity.app_keys.first()?;
    let lower = key.to_ascii_lowercase();
    if lower.contains("mdnsresponder") || lower.contains("mdns") {
        return None;
    }
    Some(key.clone())
}

pub(crate) fn is_private_name(domain: &str) -> bool {
    domain == "localhost"
        || !domain.contains('.')
        || domain.ends_with(".local")
        || domain.ends_with(".lan")
        || domain.ends_with(".internal")
        || domain.ends_with(".home")
        || domain.ends_with(".arpa")
}

fn build_record_answers(
    qname: &str,
    cname_chain: &[String],
    addresses: &[IpAddr],
    ttl: u32,
) -> Vec<DnsRecord> {
    let mut records = Vec::new();
    let mut owner = qname.to_owned();
    for target in cname_chain {
        let normalized = target.trim_end_matches('.').to_ascii_lowercase();
        if normalized.is_empty() || normalized == owner {
            continue;
        }
        records.push(DnsRecord::cname(owner.clone(), normalized.clone(), ttl));
        owner = normalized;
    }
    for address in addresses {
        match address {
            IpAddr::V4(v4) => records.push(DnsRecord::a(owner.clone(), *v4, ttl)),
            IpAddr::V6(v6) => records.push(DnsRecord::aaaa(owner.clone(), *v6, ttl)),
        }
    }
    records
}

fn effective_ttl(config: &GatewayDnsConfig, upstream_ttl: u32) -> u32 {
    let cap = config.fake_ip_ttl_seconds.clamp(1, 600);
    upstream_ttl.clamp(1, cap)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn answer_dns_query(
    ctx: &DnsIngressContext,
    router: &Arc<dyn IngressRouter>,
    identity: &TransparentIdentity,
    query_bytes: &[u8],
    upstream_hint: Option<SocketAddr>,
    transport_tcp: bool,
) -> Option<Vec<u8>> {
    let started = Instant::now();
    let question = match parse_query(query_bytes) {
        Ok(question) => question,
        Err(error) => {
            ctx.state.queries.fetch_add(1, Ordering::Relaxed);
            ctx.state.failures.fetch_add(1, Ordering::Relaxed);
            let id = error.id.unwrap_or(0);
            let rd = query_bytes
                .get(2)
                .map(|flags| flags & 0x01 != 0)
                .unwrap_or(false);
            let opcode = query_bytes
                .get(2)
                .map(|flags| (flags >> 3) & 0x0f)
                .unwrap_or(0);
            if query_bytes.len() < 12 {
                return None;
            }
            return Some(build_error_response(
                id,
                rd,
                opcode,
                error.question.as_deref(),
                error.rcode,
                transport_tcp,
            ));
        }
    };
    ctx.state.queries.fetch_add(1, Ordering::Relaxed);
    let config = ctx.config();
    let qname = question.qname.clone();
    let qtype = question.qtype;
    let app_key = app_scope(identity);
    let mut decision = DnsDecisionView {
        at_ms: now_ms(),
        domain: qname.clone(),
        qtype,
        app_key: app_key.clone(),
        rule_id: None,
        rule_label: None,
        outbound_label: None,
        outbound_kind: None,
        path: "unknown".to_owned(),
        rcode: 1,
        cached: false,
        duration_ms: 0,
    };

    macro_rules! finish {
        ($response:expr, $path:expr, $rcode:expr) => {{
            let mut response: Vec<u8> = $response;
            decision.path = $path.to_owned();
            decision.rcode = $rcode;
            decision.duration_ms = started.elapsed().as_millis() as u64;
            ctx.state.record_decision(decision.clone());
            if response.is_empty() {
                response = build_error_response(
                    question.id,
                    question.rd,
                    question.opcode,
                    Some(&question.raw_question),
                    2,
                    transport_tcp,
                );
            }
            return Some(response);
        }};
    }

    if ctx.state.is_stopping() {
        ctx.state.failures.fetch_add(1, Ordering::Relaxed);
        let response = build_question_response(&question, 2, &[], transport_tcp);
        finish!(response, "transparent_stopping", 2);
    }
    let normalized = match normalize_domain(&qname) {
        Some(domain) => domain,
        None => {
            let response = build_question_response(&question, 1, &[], transport_tcp);
            finish!(response, "formerr", 1);
        }
    };
    if question.qclass != 1 {
        match forward_checked(
            ctx,
            &question,
            query_bytes,
            &normalized,
            upstream_hint,
            transport_tcp,
        )
        .await
        {
            Ok(response) => {
                ctx.state.forwarded.fetch_add(1, Ordering::Relaxed);
                finish!(response, "forwarded", 0);
            }
            Err(()) => {
                ctx.state.failures.fetch_add(1, Ordering::Relaxed);
                let response = build_question_response(&question, 2, &[], transport_tcp);
                finish!(response, "forward_failed", 2);
            }
        }
    }
    let domain_target = match ProxyTarget::new(normalized.clone(), 443) {
        Ok(target) => target,
        Err(_) => {
            let response = build_question_response(&question, 1, &[], transport_tcp);
            finish!(response, "formerr", 1);
        }
    };
    let process_paths = identity.executable_path.iter().cloned().collect::<Vec<_>>();
    let routed = router
        .route_for_dns(&domain_target, &identity.process_names, &process_paths)
        .await;
    // Preserve LAN DNS when only the default exit is down. The router
    // refuses this bypass for explicit rules and application policies.
    let routed = routed.or_else(|failure| {
        if failure.kind == RouteFailureKind::OutboundUnavailable && is_private_name(&normalized) {
            if let Some(route) =
                router.private_direct_route(&domain_target, &identity.process_names, &process_paths)
            {
                return Ok(route);
            }
        }
        Err(failure)
    });
    let route = match routed {
        Ok(route) => route,
        Err(failure) => {
            decision.rule_id = failure.rule.as_ref().map(|rule| rule.id.clone());
            decision.rule_label = failure.rule.as_ref().map(|rule| rule.label.clone());
            if failure.kind == RouteFailureKind::RuleRejected {
                ctx.state.rejected.fetch_add(1, Ordering::Relaxed);
                let response = build_question_response(&question, 5, &[], transport_tcp);
                finish!(response, "rejected", 5);
            }
            ctx.state.failures.fetch_add(1, Ordering::Relaxed);
            let response = build_question_response(&question, 2, &[], transport_tcp);
            finish!(response, "route_failure", 2);
        }
    };
    decision.rule_id = Some(route.rule.id.clone());
    decision.rule_label = Some(route.rule.label.clone());
    decision.outbound_label = Some(route.outbound.label.clone());
    decision.outbound_kind = Some(route.outbound.kind.clone());
    let is_direct = route.outbound.kind == "direct";
    let local = ctx.resolver.is_local_domain(&normalized) || is_private_name(&normalized);
    let family_allowed = match qtype {
        1 => config.ipv4,
        28 => config.ipv6,
        _ => true,
    };

    match qtype {
        1 | 28 => {
            if !family_allowed {
                let response = build_question_response(&question, 0, &[], transport_tcp);
                finish!(response, "family_disabled", 0);
            }
            if !local && !is_direct && config.fake_ip {
                let ttl = config.fake_ip_ttl_seconds.clamp(1, 600);
                let Some(fake) = ctx.state.allocate_fake(&normalized, qtype == 28, ttl) else {
                    ctx.state.failures.fetch_add(1, Ordering::Relaxed);
                    let response = build_question_response(&question, 2, &[], transport_tcp);
                    finish!(response, "transparent_stopping", 2);
                };
                let record = match fake {
                    IpAddr::V4(v4) => DnsRecord::a(normalized.clone(), v4, ttl),
                    IpAddr::V6(v6) => DnsRecord::aaaa(normalized.clone(), v6, ttl),
                };
                let response = build_question_response(&question, 0, &[record], transport_tcp);
                ctx.state.fake_answers.fetch_add(1, Ordering::Relaxed);
                finish!(response, "fake_ip_proxy", 0);
            }
            let resolved = ctx
                .resolver
                .resolve_dns(&normalized, qtype, upstream_hint, transport_tcp)
                .await;
            match resolved {
                Ok(record) => {
                    if record.rcode != 0 {
                        ctx.state.failures.fetch_add(1, Ordering::Relaxed);
                        let response = build_question_response(
                            &question,
                            record.rcode & 0x0f,
                            &[],
                            transport_tcp,
                        );
                        finish!(
                            response,
                            if record.rcode == 3 {
                                "nxdomain"
                            } else {
                                "upstream_error"
                            },
                            record.rcode & 0x0f
                        );
                    }
                    let addresses: Vec<IpAddr> = record
                        .addresses
                        .into_iter()
                        .filter(|address| {
                            (qtype == 1 && address.is_ipv4()) || (qtype == 28 && address.is_ipv6())
                        })
                        .collect();
                    let upstream_ttl = record.ttl_seconds.max(1);
                    let ttl = if local {
                        upstream_ttl.min(600)
                    } else {
                        effective_ttl(&config, upstream_ttl)
                    };
                    if !addresses.is_empty() && !local {
                        ctx.state.record_evidence(
                            &normalized,
                            &addresses,
                            DomainEvidenceSource::DnsResponse,
                            ttl.max(1),
                            app_key.as_deref(),
                        );
                    }
                    if !local && config.fake_ip {
                        if addresses.is_empty() {
                            let hints = record.cname_chain;
                            let answers = build_record_answers(&normalized, &hints, &[], ttl);
                            let response =
                                build_question_response(&question, 0, &answers, transport_tcp);
                            finish!(response, "fake_ip_nodata", 0);
                        }
                        let Some(fake) = ctx.state.allocate_fake(&normalized, qtype == 28, ttl)
                        else {
                            ctx.state.failures.fetch_add(1, Ordering::Relaxed);
                            let response =
                                build_question_response(&question, 2, &[], transport_tcp);
                            finish!(response, "transparent_stopping", 2);
                        };
                        let mut answers =
                            build_record_answers(&normalized, &record.cname_chain, &[], ttl);
                        match fake {
                            IpAddr::V4(v4) => {
                                let owner = record
                                    .cname_chain
                                    .last()
                                    .cloned()
                                    .unwrap_or_else(|| normalized.clone());
                                answers.push(DnsRecord::a(owner, v4, ttl));
                            }
                            IpAddr::V6(v6) => {
                                let owner = record
                                    .cname_chain
                                    .last()
                                    .cloned()
                                    .unwrap_or_else(|| normalized.clone());
                                answers.push(DnsRecord::aaaa(owner, v6, ttl));
                            }
                        }
                        let response =
                            build_question_response(&question, 0, &answers, transport_tcp);
                        ctx.state.fake_answers.fetch_add(1, Ordering::Relaxed);
                        let path = if local {
                            "fake_ip_local"
                        } else if is_direct {
                            "fake_ip_direct"
                        } else {
                            "fake_ip_proxy_local_resolve"
                        };
                        finish!(response, path, 0);
                    }
                    let answers =
                        build_record_answers(&normalized, &record.cname_chain, &addresses, ttl);
                    let response = build_question_response(&question, 0, &answers, transport_tcp);
                    ctx.state.direct_answers.fetch_add(1, Ordering::Relaxed);
                    let path = if local {
                        "local_resolve"
                    } else if is_direct {
                        "direct_resolve"
                    } else {
                        "proxy_local_resolve"
                    };
                    finish!(response, path, 0);
                }
                Err(error) => {
                    ctx.state.failures.fetch_add(1, Ordering::Relaxed);
                    decision.rcode = 2;
                    let _ = error;
                    let response = build_question_response(&question, 2, &[], transport_tcp);
                    finish!(response, "resolve_failure", 2);
                }
            }
        }
        64 | 65 if !local && !is_direct && config.fake_ip => {
            let response = build_question_response(&question, 0, &[], transport_tcp);
            ctx.state.direct_answers.fetch_add(1, Ordering::Relaxed);
            finish!(response, "fake_ip_proxy_nodata", 0);
        }
        _ => match forward_checked(
            ctx,
            &question,
            query_bytes,
            &normalized,
            upstream_hint,
            transport_tcp,
        )
        .await
        {
            Ok(response) => {
                ctx.state.forwarded.fetch_add(1, Ordering::Relaxed);
                finish!(response, "forwarded", 0)
            }
            Err(()) => {
                ctx.state.failures.fetch_add(1, Ordering::Relaxed);
                let response = build_question_response(&question, 2, &[], transport_tcp);
                finish!(response, "forward_failed", 2)
            }
        },
    }
}

async fn forward_checked(
    ctx: &DnsIngressContext,
    question: &DnsQuestion,
    query_bytes: &[u8],
    domain: &str,
    upstream_hint: Option<SocketAddr>,
    transport_tcp: bool,
) -> Result<Vec<u8>, ()> {
    let response = ctx
        .resolver
        .forward_dns(query_bytes, domain, upstream_hint, transport_tcp)
        .await
        .map_err(|_| ())?;
    validate_response(question, &response).map_err(|_| ())?;
    Ok(response)
}

pub(crate) fn evidence_name(source: DomainEvidenceSource) -> &'static str {
    match source {
        DomainEvidenceSource::FlowHostname => "flow_hostname",
        DomainEvidenceSource::FakeIp => "fake_ip",
        DomainEvidenceSource::DnsResponse => "dns_response",
        DomainEvidenceSource::DnsCache => "dns_cache",
        DomainEvidenceSource::Ambiguous => "shared_ip",
        DomainEvidenceSource::Unknown => "unknown",
    }
}

pub(crate) fn dns_error_reply(
    query_bytes: &[u8],
    rcode: u8,
    transport_tcp: bool,
) -> Option<Vec<u8>> {
    let question = parse_query(query_bytes).ok()?;
    Some(build_question_response(
        &question,
        rcode,
        &[],
        transport_tcp,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_disabled_and_can_be_enabled() {
        let state = DnsIngressState::new();
        assert!(!state.config().ingress_enabled);
        assert!(!state.config().fake_ip);
        state.set_config(GatewayDnsConfig {
            ingress_enabled: true,
            fake_ip: true,
            fake_ip_ttl_seconds: 90,
            ipv4: true,
            ipv6: false,
            ambiguous_policy: AmbiguousDomainPolicy::UseDefaultRules,
        });
        let config = state.config();
        assert!(config.ingress_enabled && config.fake_ip);
        assert_eq!(config.fake_ip_ttl_seconds, 90);
        assert_eq!(
            config.ambiguous_policy,
            AmbiguousDomainPolicy::UseDefaultRules
        );
    }

    #[test]
    fn recent_decision_ring_is_bounded() {
        let state = DnsIngressState::new();
        for index in 0..(RECENT_LIMIT + 10) {
            state.record_decision(DnsDecisionView {
                at_ms: index as u64,
                domain: format!("d{index}.test"),
                qtype: 1,
                app_key: None,
                rule_id: None,
                rule_label: None,
                outbound_label: None,
                outbound_kind: None,
                path: "forwarded".to_owned(),
                rcode: 0,
                cached: false,
                duration_ms: 1,
            });
        }
        let recent = state.recent_decisions();
        assert_eq!(recent.len(), RECENT_LIMIT);
        assert_eq!(recent[0].domain, format!("d{}.test", RECENT_LIMIT + 9));
        assert_eq!(recent[RECENT_LIMIT - 1].domain, "d10.test");
    }

    #[test]
    fn concurrent_fake_ip_saves_publish_complete_mappings_without_stealing_temporary_files() {
        let dir = std::env::temp_dir().join(format!("muxlayer-dns-burst-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("dns-fake-ip-state.json");
        let other = path.with_extension("json.tmp");
        std::fs::write(&other, "unrelated pending write").unwrap();
        let state = DnsIngressState::new();
        state.set_persist_path(Some(path.clone()));
        let start = std::sync::Barrier::new(32);
        let allocations = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..32)
                .map(|index| {
                    let domain = format!("concurrent-{index}.test");
                    let (state, start, path) = (&state, &start, &path);
                    scope.spawn(move || {
                        start.wait();
                        let ip = state.allocate_fake(&domain, false, 120).unwrap();
                        let visible = std::fs::read(path)
                            .ok()
                            .and_then(|bytes| {
                                serde_json::from_slice::<serde_json::Value>(&bytes).ok()
                            })
                            .is_some_and(|snapshot| {
                                snapshot["entries"].as_array().is_some_and(|entries| {
                                    entries.iter().any(|item| item["domain"] == domain)
                                })
                            });
                        (ip, domain, visible)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });
        let reloaded = DnsIngressState::new();
        reloaded.set_persist_path(Some(path));
        let other_contents = std::fs::read_to_string(other).ok();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(other_contents.as_deref(), Some("unrelated pending write"));
        for (ip, domain, visible) in allocations {
            assert!(visible, "published state missing {domain} after allocation");
            assert_eq!(reloaded.lookup_fake(ip).as_deref(), Some(domain.as_str()));
        }
    }

    #[test]
    fn fake_state_persists_and_network_change_clears_evidence() {
        let dir = std::env::temp_dir().join(format!("mlr92-dns-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("dns-state.json");
        let state = DnsIngressState::new();
        state.set_persist_path(Some(path.clone()));
        let ip = state
            .allocate_fake("persist-gw.test", false, 120)
            .expect("fake");
        assert_eq!(state.lookup_fake(ip).as_deref(), Some("persist-gw.test"));
        state.save_state();
        let reloaded = DnsIngressState::new();
        reloaded.set_persist_path(Some(path.clone()));
        assert_eq!(reloaded.lookup_fake(ip).as_deref(), Some("persist-gw.test"));
        reloaded.record_evidence(
            "persist-gw.test",
            &[ip],
            DomainEvidenceSource::DnsResponse,
            60,
            None,
        );
        assert!(reloaded.lookup_attribution(ip, &[]).is_known_for_test());
        reloaded.clear_on_network_change();
        assert_eq!(reloaded.lookup_fake(ip), None);
        assert_eq!(reloaded.lookup_attribution(ip, &[]), Attribution::Unknown);
        let _ = std::fs::remove_dir_all(&dir);
    }

    impl Attribution {
        fn is_known_for_test(&self) -> bool {
            matches!(self, Attribution::Known { .. })
        }
    }

    fn test_fnv1a64(value: &str) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in value.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    fn colliding_domains(count: usize) -> Vec<String> {
        let mut slots: std::collections::HashMap<u64, Vec<String>> =
            std::collections::HashMap::new();
        for index in 0..400_000u32 {
            let domain = format!("gwq{index}.test");
            let slot = test_fnv1a64(&domain) % u64::from(crate::domain::FAKE_V4_CAPACITY);
            let list = slots.entry(slot).or_default();
            list.push(domain);
            if list.len() >= count {
                return list.clone();
            }
        }
        panic!("no {count}-way collision found");
    }

    #[test]
    fn network_change_clear_quarantines_fake_ips_and_persists_release() {
        let dir =
            std::env::temp_dir().join(format!("mlr922-dns-quarantine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("dns-state.json");
        let state = DnsIngressState::new();
        state.set_persist_path(Some(path.clone()));
        let domains = colliding_domains(2);
        let old = state.allocate_fake(&domains[0], false, 60).expect("fake");
        state.clear_on_network_change();
        assert_eq!(state.lookup_fake(old), None);
        let persisted = std::fs::read_to_string(&path).expect("persisted state");
        let parsed: serde_json::Value = serde_json::from_str(&persisted).unwrap();
        assert!(parsed["entries"].as_array().unwrap().is_empty());
        assert!(
            parsed["released"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["address"] == old.to_string())),
            "cleared fake addresses must be quarantined in persisted state"
        );
        let next = state.allocate_fake(&domains[1], false, 60).expect("fake");
        assert_ne!(
            next, old,
            "cleared fake address must not be reassigned to another domain"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_ip_uniformity_only_accepts_identical_outbound_outcomes() {
        let direct = crate::connections::OutboundRef {
            id: "__direct__".to_owned(),
            label: "DIRECT".to_owned(),
            kind: "direct".to_owned(),
        };
        let proxy = crate::connections::OutboundRef {
            id: "outline".to_owned(),
            label: "Outline".to_owned(),
            kind: "shadowsocks".to_owned(),
        };
        let reject = crate::connections::OutboundRef {
            id: "__reject__".to_owned(),
            label: "REJECT".to_owned(),
            kind: "reject".to_owned(),
        };
        assert!(same_outbound_refs(&direct, &direct.clone()));
        assert!(!same_outbound_refs(&direct, &proxy));
        assert!(!same_outbound_refs(&direct, &reject));
        assert!(!same_outbound_refs(&proxy, &reject));
    }
}
