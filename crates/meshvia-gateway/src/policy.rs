//! Ordered traffic rules and gateway modes.
//!
//! The policy is a pure, compiled snapshot. It decides which outbound a new
//! connection should use; it never opens a connection, resolves DNS or falls
//! back to another exit. The ingress asks for a decision, resolves a hostname
//! only when a CIDR rule actually needs it, and then uses the returned target.

use std::collections::BTreeSet;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use meshvia_types::{ErrorCode, MeshError};

use crate::proxy::ProxyTarget;

pub const DEFAULT_RULE_ID: &str = "__default__";
pub const MODE_RULE_ID: &str = "__mode__";
pub const MAX_RULES: usize = 256;
pub const MAX_RULE_ID: usize = 64;
const MAX_DOMAIN: usize = 253;
const MAX_RULE_VALUE: usize = 256;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GatewayMode {
    /// Ordered rules decide every new connection.
    #[default]
    Rule,
    /// Every connection uses the default exit.
    Global,
    /// Every connection is direct; rules are not evaluated.
    Direct,
}

impl GatewayMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::Global => "global",
            Self::Direct => "direct",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayRuleKind {
    Domain,
    DomainSuffix,
    IpCidr,
}

impl GatewayRuleKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Domain => "domain",
            Self::DomainSuffix => "domain_suffix",
            Self::IpCidr => "ip_cidr",
        }
    }

    pub const fn wire_label(self) -> &'static str {
        match self {
            Self::Domain => "DOMAIN",
            Self::DomainSuffix => "DOMAIN-SUFFIX",
            Self::IpCidr => "IP-CIDR",
        }
    }
}

/// What a rule does with a matched connection. `DefaultExit` follows the
/// proxy page's selected default exit at compile time, so an existing
/// configuration with only `default_outbound` keeps its old behaviour.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuleTarget {
    Direct,
    Reject,
    #[default]
    DefaultExit,
    Outbound {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayRuleConfig {
    pub id: String,
    pub kind: GatewayRuleKind,
    pub value: String,
    pub target: RuleTarget,
}

impl GatewayRuleConfig {
    /// Validate and normalize the value. The returned string is the canonical
    /// form that is persisted and displayed.
    pub fn normalized_value(&self) -> Result<String, MeshError> {
        match self.kind {
            GatewayRuleKind::Domain => normalize_domain(&self.value, false),
            GatewayRuleKind::DomainSuffix => normalize_domain(&self.value, true),
            GatewayRuleKind::IpCidr => {
                let cidr = Cidr::parse(&self.value)?;
                Ok(cidr.to_string())
            }
        }
    }

    pub fn validate(&self, outbound_ids: &BTreeSet<String>) -> Result<(), MeshError> {
        valid_rule_id(&self.id)?;
        if self.value.trim().is_empty() || self.value.chars().count() > MAX_RULE_VALUE {
            return Err(invalid("rule value must be 1..=256 characters"));
        }
        let normalized = self.normalized_value()?;
        if normalized.chars().count() > MAX_RULE_VALUE {
            return Err(invalid("normalized rule value is too long"));
        }
        validate_target(&self.target, outbound_ids)
    }

    pub fn label(&self) -> String {
        let value = self
            .normalized_value()
            .unwrap_or_else(|_| self.value.trim().to_ascii_lowercase());
        format!("{} {}", self.kind.wire_label(), value)
    }
}

pub fn validate_target(
    target: &RuleTarget,
    outbound_ids: &BTreeSet<String>,
) -> Result<(), MeshError> {
    if let RuleTarget::Outbound { id } = target {
        valid_rule_id(id).map_err(|_| invalid("rule target outbound id is invalid"))?;
        if !outbound_ids.contains(id) {
            return Err(invalid(
                "a rule references an outbound that is not configured",
            ));
        }
    }
    Ok(())
}

fn valid_rule_id(id: &str) -> Result<(), MeshError> {
    if id.is_empty()
        || id.chars().count() > MAX_RULE_ID
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(invalid(
            "rule/outbound id must be 1..=64 letters, digits, '-' or '_'",
        ));
    }
    Ok(())
}

fn normalize_domain(value: &str, suffix: bool) -> Result<String, MeshError> {
    let mut value = value.trim().to_ascii_lowercase();
    if suffix {
        value = value
            .strip_prefix("*.")
            .or_else(|| value.strip_prefix('.'))
            .unwrap_or(&value)
            .to_owned();
    }
    if let Some(stripped) = value.strip_suffix('.') {
        value = stripped.to_owned();
    }
    if value.is_empty()
        || value.len() > MAX_DOMAIN
        || value.starts_with('.')
        || value.contains("..")
        || value.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '/' | ':' | '*' | '@')
        })
        || !value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_')
        })
    {
        return Err(invalid("rule domain is not a valid hostname"));
    }
    if value.parse::<IpAddr>().is_ok() {
        return Err(invalid(
            "domain rules must not contain an IP address; use the IP 网段 rule type",
        ));
    }
    Ok(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cidr {
    network: IpAddr,
    prefix: u8,
}

impl Cidr {
    fn parse(value: &str) -> Result<Self, MeshError> {
        let value = value.trim();
        if value.is_empty() || value.len() > 64 || value.chars().any(char::is_whitespace) {
            return Err(invalid("IP 网段格式无效"));
        }
        let (host, prefix) = match value.rsplit_once('/') {
            Some((host, prefix)) => (host, Some(prefix)),
            None => (value, None),
        };
        let address: IpAddr = host.parse().map_err(|_| invalid("IP 网段地址无效"))?;
        let prefix = match prefix {
            Some(prefix) => prefix
                .parse::<u8>()
                .map_err(|_| invalid("IP 网段前缀无效"))?,
            None => match address {
                IpAddr::V4(_) => 32,
                IpAddr::V6(_) => 128,
            },
        };
        let limit = match address {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        if prefix > limit {
            return Err(invalid("IP 网段前缀超出地址族范围"));
        }
        let network = match address {
            IpAddr::V4(address) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(prefix))
                };
                IpAddr::V4(std::net::Ipv4Addr::from(u32::from(address) & mask))
            }
            IpAddr::V6(address) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(prefix))
                };
                IpAddr::V6(std::net::Ipv6Addr::from(u128::from(address) & mask))
            }
        };
        Ok(Self { network, prefix })
    }

    fn contains(&self, address: IpAddr) -> bool {
        match (self.network, address) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(self.prefix))
                };
                (u32::from(network) & mask) == (u32::from(address) & mask)
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(self.prefix))
                };
                (u128::from(network) & mask) == (u128::from(address) & mask)
            }
            _ => false,
        }
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}", self.network, self.prefix)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledTarget {
    pub outbound_id: Option<String>,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
}

impl CompiledTarget {
    pub fn direct() -> Self {
        Self {
            outbound_id: None,
            label: "DIRECT".to_owned(),
            kind: "direct".to_owned(),
            enabled: true,
        }
    }

    pub fn reject() -> Self {
        Self {
            outbound_id: None,
            label: "REJECT".to_owned(),
            kind: "reject".to_owned(),
            enabled: true,
        }
    }

    pub fn is_reject(&self) -> bool {
        self.kind == "reject"
    }

    pub fn is_direct(&self) -> bool {
        self.kind == "direct"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRule {
    pub id: String,
    pub kind: Option<GatewayRuleKind>,
    pub value: String,
    pub label: String,
    pub target: CompiledTarget,
    domain: Option<String>,
    cidr: Option<Cidr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledPolicy {
    pub mode: GatewayMode,
    pub rules: Vec<CompiledRule>,
    pub default: CompiledRule,
    pub global: CompiledTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Matched {
        rule_id: String,
        rule_label: String,
        target: CompiledTarget,
        resolved_ips: Vec<IpAddr>,
    },
    NeedDns,
}

impl CompiledPolicy {
    pub fn compile(
        mode: GatewayMode,
        rules: &[GatewayRuleConfig],
        default_target: &RuleTarget,
        default_outbound: Option<&str>,
        outbounds: &[CompiledOutbound],
    ) -> Result<Self, MeshError> {
        let ids: BTreeSet<String> = outbounds.iter().map(|item| item.id.clone()).collect();
        if rules.len() > MAX_RULES {
            return Err(invalid("最多只能配置 256 条规则"));
        }
        let default_exit = match default_outbound {
            None => CompiledTarget::direct(),
            Some(id) => outbound_target(outbounds, id, true)?,
        };
        let global = default_exit.clone();
        let mut compiled = Vec::with_capacity(rules.len());
        let mut seen = BTreeSet::new();
        for rule in rules {
            rule.validate(&ids)?;
            if !seen.insert(rule.id.clone()) {
                return Err(invalid("规则 id 重复"));
            }
            let normalized = rule.normalized_value()?;
            let target = resolve_target(&rule.target, outbounds, &default_exit)?;
            let (domain, cidr) = match rule.kind {
                GatewayRuleKind::Domain | GatewayRuleKind::DomainSuffix => {
                    (Some(normalized.clone()), None)
                }
                GatewayRuleKind::IpCidr => (
                    None,
                    Some(Cidr::parse(&normalized).expect("normalized CIDR parses")),
                ),
            };
            compiled.push(CompiledRule {
                id: rule.id.clone(),
                kind: Some(rule.kind),
                value: normalized.clone(),
                label: format!("{} {}", rule.kind.wire_label(), normalized),
                target,
                domain,
                cidr,
            });
        }
        validate_target(default_target, &ids)?;
        let default = CompiledRule {
            id: DEFAULT_RULE_ID.to_owned(),
            kind: None,
            value: String::new(),
            label: "默认规则".to_owned(),
            target: resolve_target(default_target, outbounds, &default_exit)?,
            domain: None,
            cidr: None,
        };
        Ok(Self {
            mode,
            rules: compiled,
            default,
            global,
        })
    }

    /// Decide one target. `resolved` must contain the local DNS answers when
    /// the caller has already resolved the hostname for CIDR matching.
    pub fn decide(&self, target: &ProxyTarget, resolved: &[IpAddr]) -> PolicyDecision {
        if self.mode == GatewayMode::Direct {
            return PolicyDecision::Matched {
                rule_id: MODE_RULE_ID.to_owned(),
                rule_label: "直连模式".to_owned(),
                target: CompiledTarget::direct(),
                resolved_ips: resolved.to_vec(),
            };
        }
        if self.mode == GatewayMode::Global {
            return PolicyDecision::Matched {
                rule_id: MODE_RULE_ID.to_owned(),
                rule_label: "全局模式".to_owned(),
                target: self.global.clone(),
                resolved_ips: resolved.to_vec(),
            };
        }
        let host = normalize_host(&target.host);
        let literal = host.parse::<IpAddr>().ok();
        for rule in &self.rules {
            let matched = match rule.kind {
                Some(GatewayRuleKind::Domain) => {
                    literal.is_none() && rule.domain.as_deref() == Some(host.as_str())
                }
                Some(GatewayRuleKind::DomainSuffix) => {
                    literal.is_none()
                        && rule
                            .domain
                            .as_deref()
                            .map(|suffix| host_matches_suffix(&host, suffix))
                            .unwrap_or(false)
                }
                Some(GatewayRuleKind::IpCidr) => {
                    let cidr = rule.cidr.expect("compiled CIDR rule has a CIDR");
                    match literal {
                        Some(address) => cidr.contains(address),
                        None => {
                            if resolved.is_empty() {
                                return PolicyDecision::NeedDns;
                            }
                            resolved
                                .iter()
                                .copied()
                                .any(|address| cidr.contains(address))
                        }
                    }
                }
                None => false,
            };
            if matched {
                return PolicyDecision::Matched {
                    rule_id: rule.id.clone(),
                    rule_label: rule.label.clone(),
                    target: rule.target.clone(),
                    resolved_ips: resolved.to_vec(),
                };
            }
        }
        PolicyDecision::Matched {
            rule_id: self.default.id.clone(),
            rule_label: self.default.label.clone(),
            target: self.default.target.clone(),
            resolved_ips: resolved.to_vec(),
        }
    }
}

fn host_matches_suffix(host: &str, suffix: &str) -> bool {
    host == suffix
        || host
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

pub fn normalize_host(host: &str) -> String {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    match host.parse::<IpAddr>() {
        Ok(address) => address.to_string(),
        Err(_) => host.trim_end_matches('.').to_ascii_lowercase(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledOutbound {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
}

fn outbound_target(
    outbounds: &[CompiledOutbound],
    id: &str,
    require_enabled: bool,
) -> Result<CompiledTarget, MeshError> {
    let outbound = outbounds
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(|| invalid("规则引用的节点不存在"))?;
    if require_enabled && !outbound.enabled {
        return Err(invalid("默认出口节点已被禁用"));
    }
    Ok(CompiledTarget {
        outbound_id: Some(outbound.id.clone()),
        label: outbound.label.clone(),
        kind: outbound.kind.clone(),
        enabled: outbound.enabled,
    })
}

fn resolve_target(
    target: &RuleTarget,
    outbounds: &[CompiledOutbound],
    default_exit: &CompiledTarget,
) -> Result<CompiledTarget, MeshError> {
    match target {
        RuleTarget::Direct => Ok(CompiledTarget::direct()),
        RuleTarget::Reject => Ok(CompiledTarget::reject()),
        RuleTarget::DefaultExit => Ok(default_exit.clone()),
        RuleTarget::Outbound { id } => outbound_target(outbounds, id, false),
    }
}

fn invalid(message: impl AsRef<str>) -> MeshError {
    MeshError::with_context(ErrorCode::InvalidConfiguration, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outbound(id: &str, label: &str, kind: &str) -> CompiledOutbound {
        CompiledOutbound {
            id: id.to_owned(),
            label: label.to_owned(),
            kind: kind.to_owned(),
            enabled: true,
        }
    }

    fn rule(id: &str, kind: GatewayRuleKind, value: &str, target: RuleTarget) -> GatewayRuleConfig {
        GatewayRuleConfig {
            id: id.to_owned(),
            kind,
            value: value.to_owned(),
            target,
        }
    }

    fn target(host: &str) -> ProxyTarget {
        ProxyTarget::new(host, 443).unwrap()
    }

    fn outbounds() -> Vec<CompiledOutbound> {
        vec![
            outbound("ob_a", "节点 A", "http_connect"),
            outbound("ob_b", "节点 B", "socks5"),
        ]
    }

    #[test]
    fn suffix_matches_the_domain_and_subdomains_but_not_a_sibling() {
        let policy = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[rule(
                "r1",
                GatewayRuleKind::DomainSuffix,
                "*.example.com",
                RuleTarget::Outbound {
                    id: "ob_a".to_owned(),
                },
            )],
            &RuleTarget::Direct,
            None,
            &outbounds(),
        )
        .unwrap();
        for host in ["example.com", "www.example.com", "a.b.example.com"] {
            match policy.decide(&target(host), &[]) {
                PolicyDecision::Matched { target, .. } => {
                    assert_eq!(target.outbound_id.as_deref(), Some("ob_a"), "{host}");
                }
                other => panic!("unexpected decision for {host}: {other:?}"),
            }
        }
        for host in ["notexample.com", "example.com.evil.test"] {
            match policy.decide(&target(host), &[]) {
                PolicyDecision::Matched {
                    rule_id, target, ..
                } => {
                    assert_eq!(rule_id, DEFAULT_RULE_ID, "{host}");
                    assert!(target.is_direct(), "{host}");
                }
                other => panic!("unexpected decision for {host}: {other:?}"),
            }
        }
    }

    #[test]
    fn first_matching_rule_wins() {
        let policy = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[
                rule(
                    "r1",
                    GatewayRuleKind::DomainSuffix,
                    "example.com",
                    RuleTarget::Direct,
                ),
                rule(
                    "r2",
                    GatewayRuleKind::Domain,
                    "api.example.com",
                    RuleTarget::Outbound {
                        id: "ob_b".to_owned(),
                    },
                ),
            ],
            &RuleTarget::Direct,
            None,
            &outbounds(),
        )
        .unwrap();
        let decision = policy.decide(&target("api.example.com"), &[]);
        assert!(matches!(
            decision,
            PolicyDecision::Matched { ref rule_id, ref target, .. }
                if rule_id == "r1" && target.is_direct()
        ));
    }

    #[test]
    fn cidr_needs_dns_then_matches_resolved_addresses() {
        let policy = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[rule(
                "r1",
                GatewayRuleKind::IpCidr,
                "10.20.0.0/16",
                RuleTarget::Outbound {
                    id: "ob_b".to_owned(),
                },
            )],
            &RuleTarget::Direct,
            None,
            &outbounds(),
        )
        .unwrap();
        assert_eq!(
            policy.decide(&target("internal.example"), &[]),
            PolicyDecision::NeedDns
        );
        let addresses = vec!["10.20.4.5".parse().unwrap()];
        let decision = policy.decide(&target("internal.example"), &addresses);
        assert!(matches!(
            decision,
            PolicyDecision::Matched { ref target, .. }
                if target.outbound_id.as_deref() == Some("ob_b")
        ));
        let outside = vec!["10.21.4.5".parse().unwrap()];
        assert!(matches!(
            policy.decide(&target("internal.example"), &outside),
            PolicyDecision::Matched { rule_id, .. } if rule_id == DEFAULT_RULE_ID
        ));
    }

    #[test]
    fn ip_literal_matches_cidr_without_dns() {
        let policy = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[
                rule(
                    "r1",
                    GatewayRuleKind::IpCidr,
                    "203.0.113.0/24",
                    RuleTarget::Reject,
                ),
                rule(
                    "r2",
                    GatewayRuleKind::IpCidr,
                    "2001:db8::/32",
                    RuleTarget::Outbound {
                        id: "ob_a".to_owned(),
                    },
                ),
            ],
            &RuleTarget::Direct,
            None,
            &outbounds(),
        )
        .unwrap();
        assert!(matches!(
            policy.decide(&target("203.0.113.9"), &[]),
            PolicyDecision::Matched { ref target, .. } if target.is_reject()
        ));
        assert!(matches!(
            policy.decide(&target("2001:db8::5"), &[]),
            PolicyDecision::Matched { ref target, .. }
                if target.outbound_id.as_deref() == Some("ob_a")
        ));
    }

    #[test]
    fn global_and_direct_modes_ignore_rules_but_not_each_other() {
        let rules = [rule(
            "r1",
            GatewayRuleKind::DomainSuffix,
            "example.com",
            RuleTarget::Reject,
        )];
        let global = CompiledPolicy::compile(
            GatewayMode::Global,
            &rules,
            &RuleTarget::DefaultExit,
            Some("ob_b"),
            &outbounds(),
        )
        .unwrap();
        assert!(matches!(
            global.decide(&target("example.com"), &[]),
            PolicyDecision::Matched { ref target, .. }
                if target.outbound_id.as_deref() == Some("ob_b")
        ));
        let direct = CompiledPolicy::compile(
            GatewayMode::Direct,
            &rules,
            &RuleTarget::DefaultExit,
            Some("ob_b"),
            &outbounds(),
        )
        .unwrap();
        assert!(matches!(
            direct.decide(&target("example.com"), &[]),
            PolicyDecision::Matched { ref target, .. } if target.is_direct()
        ));
    }

    #[test]
    fn default_rule_follows_the_selected_default_exit() {
        let policy = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[],
            &RuleTarget::DefaultExit,
            Some("ob_a"),
            &outbounds(),
        )
        .unwrap();
        let decision = policy.decide(&target("unmatched.example"), &[]);
        assert!(matches!(
            decision,
            PolicyDecision::Matched {
                ref rule_id,
                ref target,
                ..
            } if rule_id == DEFAULT_RULE_ID
                && target.outbound_id.as_deref() == Some("ob_a")
        ));
    }

    #[test]
    fn default_target_can_be_reject_or_a_specific_node() {
        let reject = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[],
            &RuleTarget::Reject,
            Some("ob_a"),
            &outbounds(),
        )
        .unwrap();
        assert!(matches!(
            reject.decide(&target("any.example"), &[]),
            PolicyDecision::Matched { ref target, .. } if target.is_reject()
        ));
        let node = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[],
            &RuleTarget::Outbound {
                id: "ob_b".to_owned(),
            },
            None,
            &outbounds(),
        )
        .unwrap();
        assert!(matches!(
            node.decide(&target("any.example"), &[]),
            PolicyDecision::Matched { ref target, .. }
                if target.outbound_id.as_deref() == Some("ob_b")
        ));
    }

    #[test]
    fn invalid_rules_are_rejected() {
        let ids: BTreeSet<String> = outbounds().into_iter().map(|item| item.id).collect();
        assert!(
            rule("r1", GatewayRuleKind::Domain, "1.2.3.4", RuleTarget::Direct)
                .validate(&ids)
                .is_err()
        );
        assert!(rule(
            "r1",
            GatewayRuleKind::Domain,
            "https://example.com",
            RuleTarget::Direct
        )
        .validate(&ids)
        .is_err());
        assert!(rule(
            "bad id",
            GatewayRuleKind::Domain,
            "example.com",
            RuleTarget::Direct
        )
        .validate(&ids)
        .is_err());
        assert!(rule(
            "r1",
            GatewayRuleKind::Domain,
            "example.com",
            RuleTarget::Outbound {
                id: "missing".to_owned()
            }
        )
        .validate(&ids)
        .is_err());
        assert!(rule(
            "r1",
            GatewayRuleKind::IpCidr,
            "10.0.0.0/33",
            RuleTarget::Direct
        )
        .validate(&ids)
        .is_err());
        assert!(rule(
            "r1",
            GatewayRuleKind::IpCidr,
            "not-a-cidr",
            RuleTarget::Direct
        )
        .validate(&ids)
        .is_err());
    }

    #[test]
    fn cidr_values_are_canonicalized() {
        assert_eq!(Cidr::parse("10.1.2.3/8").unwrap().to_string(), "10.0.0.0/8");
        assert_eq!(
            Cidr::parse("2001:db8::1").unwrap().to_string(),
            "2001:db8::1/128"
        );
        assert!(Cidr::parse("10.0.0.0/8")
            .unwrap()
            .contains("10.9.9.9".parse().unwrap()));
        assert!(!Cidr::parse("10.0.0.0/8")
            .unwrap()
            .contains("11.9.9.9".parse().unwrap()));
    }

    #[test]
    fn duplicate_rule_ids_are_rejected_at_compile_time() {
        let duplicate = [
            rule(
                "r1",
                GatewayRuleKind::Domain,
                "a.example",
                RuleTarget::Direct,
            ),
            rule(
                "r1",
                GatewayRuleKind::Domain,
                "b.example",
                RuleTarget::Direct,
            ),
        ];
        assert!(CompiledPolicy::compile(
            GatewayMode::Rule,
            &duplicate,
            &RuleTarget::Direct,
            None,
            &outbounds(),
        )
        .is_err());
    }

    #[test]
    fn host_normalization_is_case_and_dot_insensitive() {
        assert_eq!(normalize_host("Example.COM."), "example.com");
        assert_eq!(normalize_host("[2001:DB8::1]"), "2001:db8::1");
    }
}
