//! Ordered traffic rules and gateway modes.
//!
//! The policy is a pure, compiled snapshot. It decides which outbound a new
//! connection should use; it never opens a connection, resolves DNS or falls
//! back to another exit. The ingress asks for a decision, resolves a hostname
//! only when a CIDR rule actually needs it, and then uses the returned target.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use meshvia_types::{ErrorCode, MeshError};

use crate::proxy::ProxyTarget;

pub const DEFAULT_RULE_ID: &str = "__default__";
pub const MODE_RULE_ID: &str = "__mode__";
pub const MAX_RULES: usize = 8192;
pub const MAX_RULE_SETS: usize = 64;
pub const MAX_RULE_SET_ENTRIES: usize = 50_000;
pub const MAX_GROUPS: usize = 64;
pub const MAX_RULE_ID: usize = 64;
const MAX_DOMAIN: usize = 253;
const MAX_RULE_VALUE: usize = 256;
const MAX_PROCESS_PATH: usize = 1024;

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
    DomainKeyword,
    IpCidr,
    Port,
    RuleSet,
    ProcessName,
    ProcessPath,
}

impl GatewayRuleKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Domain => "domain",
            Self::DomainSuffix => "domain_suffix",
            Self::DomainKeyword => "domain_keyword",
            Self::IpCidr => "ip_cidr",
            Self::Port => "port",
            Self::RuleSet => "rule_set",
            Self::ProcessName => "process_name",
            Self::ProcessPath => "process_path",
        }
    }

    pub const fn wire_label(self) -> &'static str {
        match self {
            Self::Domain => "DOMAIN",
            Self::DomainSuffix => "DOMAIN-SUFFIX",
            Self::DomainKeyword => "DOMAIN-KEYWORD",
            Self::IpCidr => "IP-CIDR",
            Self::Port => "PORT",
            Self::RuleSet => "RULE-SET",
            Self::ProcessName => "PROCESS-NAME",
            Self::ProcessPath => "PROCESS-PATH",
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
    Group {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayRuleConfig {
    pub id: String,
    pub kind: GatewayRuleKind,
    pub value: String,
    pub target: RuleTarget,
    /// Clash `no-resolve`: an IP rule that is skipped for a hostname target
    /// instead of triggering DNS resolution. Ignored/false for other kinds.
    #[serde(default)]
    pub no_resolve: bool,
}

impl GatewayRuleConfig {
    /// Validate and normalize the value. The returned string is the canonical
    /// form that is persisted and displayed.
    pub fn normalized_value(&self) -> Result<String, MeshError> {
        match self.kind {
            GatewayRuleKind::Domain => normalize_domain(&self.value, false),
            GatewayRuleKind::DomainSuffix => normalize_domain(&self.value, true),
            GatewayRuleKind::DomainKeyword => normalize_keyword(&self.value),
            GatewayRuleKind::IpCidr => {
                let cidr = Cidr::parse(&self.value)?;
                Ok(cidr.to_string())
            }
            GatewayRuleKind::Port => {
                let (start, end) = parse_port_range(&self.value)?;
                if start == end {
                    Ok(start.to_string())
                } else {
                    Ok(format!("{start}-{end}"))
                }
            }
            GatewayRuleKind::RuleSet => {
                let id = self.value.trim();
                valid_rule_id(id).map_err(|_| invalid("规则集 id 无效"))?;
                Ok(id.to_owned())
            }
            GatewayRuleKind::ProcessName => {
                let name = self.value.trim();
                if name.is_empty()
                    || name.chars().count() > 255
                    || name.chars().any(|c| c.is_control() || c == '/')
                {
                    return Err(invalid("进程名称无效"));
                }
                Ok(name.to_owned())
            }
            GatewayRuleKind::ProcessPath => {
                let path = self.value.trim();
                if path.is_empty()
                    || path.len() > MAX_PROCESS_PATH
                    || !path.starts_with('/')
                    || path.contains("..")
                    || path.chars().any(|c| c.is_control() || c == '\0')
                {
                    return Err(invalid("进程路径无效（需为绝对路径）"));
                }
                Ok(path.to_owned())
            }
        }
    }

    pub fn validate(&self, outbound_ids: &BTreeSet<String>) -> Result<(), MeshError> {
        valid_rule_id(&self.id)?;
        let value_limit = if self.kind == GatewayRuleKind::ProcessPath {
            MAX_PROCESS_PATH
        } else {
            MAX_RULE_VALUE
        };
        if self.value.trim().is_empty() || self.value.chars().count() > value_limit {
            return Err(invalid(format!(
                "rule value must be 1..={value_limit} characters"
            )));
        }
        let normalized = self.normalized_value()?;
        if normalized.chars().count() > value_limit {
            return Err(invalid("normalized rule value is too long"));
        }
        if self.no_resolve
            && !matches!(
                self.kind,
                GatewayRuleKind::IpCidr | GatewayRuleKind::RuleSet
            )
        {
            return Err(invalid("no-resolve is only valid for IP rules"));
        }
        match &self.target {
            // Group membership is validated by CompiledPolicy::compile_with_extensions.
            RuleTarget::Group { id } => {
                valid_rule_id(id).map_err(|_| invalid("规则目标策略组 id 无效"))
            }
            other => validate_target(other, outbound_ids),
        }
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
    validate_target_with_groups(target, outbound_ids, &BTreeSet::new())
}

pub fn validate_target_with_groups(
    target: &RuleTarget,
    outbound_ids: &BTreeSet<String>,
    group_ids: &BTreeSet<String>,
) -> Result<(), MeshError> {
    match target {
        RuleTarget::Outbound { id } => {
            valid_rule_id(id).map_err(|_| invalid("rule target outbound id is invalid"))?;
            if !outbound_ids.contains(id) {
                return Err(invalid(
                    "a rule references an outbound that is not configured",
                ));
            }
        }
        RuleTarget::Group { id } => {
            valid_rule_id(id).map_err(|_| invalid("rule target group id is invalid"))?;
            if !group_ids.contains(id) {
                return Err(invalid(
                    "a rule references a policy group that is not configured",
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/// A named local rule set used by `RULE-SET` rules.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayRuleSetKind {
    Domain,
    IpCidr,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayRuleSetConfig {
    pub id: String,
    pub kind: GatewayRuleSetKind,
    #[serde(default)]
    pub entries: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayGroupKind {
    Select,
    UrlTest,
    Fallback,
    LoadBalance,
}

impl GatewayGroupKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::UrlTest => "url_test",
            Self::Fallback => "fallback",
            Self::LoadBalance => "load_balance",
        }
    }
}

fn default_group_interval() -> u32 {
    300
}
fn default_group_timeout() -> u32 {
    4_000
}
fn default_group_tolerance() -> u32 {
    50
}
fn default_group_cooldown() -> u32 {
    60
}

/// A policy group selects one concrete outbound per new connection from its
/// members according to its strategy and the latest probe health.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayGroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default = "default_group_kind")]
    pub kind: GatewayGroupKind,
    pub members: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<String>,
    #[serde(default = "default_group_interval")]
    pub interval_seconds: u32,
    #[serde(default = "default_group_timeout")]
    pub timeout_ms: u32,
    #[serde(default = "default_group_tolerance")]
    pub tolerance_ms: u32,
    #[serde(default = "default_group_cooldown")]
    pub cooldown_seconds: u32,
}

fn default_group_kind() -> GatewayGroupKind {
    GatewayGroupKind::Select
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

fn normalize_keyword(value: &str) -> Result<String, MeshError> {
    let keyword = value.trim().to_ascii_lowercase();
    if keyword.is_empty()
        || keyword.chars().count() > 128
        || keyword.chars().any(|character| {
            character.is_whitespace()
                || character.is_control()
                || matches!(character, '/' | '\\' | '*' | '?' | '@' | ':' | '[' | ']')
        })
    {
        return Err(invalid("域名关键字无效"));
    }
    Ok(keyword)
}

fn parse_port_range(value: &str) -> Result<(u16, u16), MeshError> {
    let trimmed = value.trim();
    let parse = |text: &str| -> Result<u16, MeshError> {
        let port = text
            .parse::<u16>()
            .map_err(|_| invalid("端口规则格式无效"))?;
        if port == 0 {
            return Err(invalid("端口需为 1..=65535"));
        }
        Ok(port)
    };
    if let Some((start, end)) = trimmed.split_once('-') {
        let start = parse(start)?;
        let end = parse(end)?;
        if start > end {
            return Err(invalid("端口范围起止顺序错误"));
        }
        return Ok((start, end));
    }
    let port = parse(trimmed)?;
    Ok((port, port))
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
pub struct Cidr {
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
    /// Set when the rule targets a policy group; resolved per connection.
    pub group_id: Option<String>,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
}

impl CompiledTarget {
    pub fn direct() -> Self {
        Self {
            outbound_id: None,
            group_id: None,
            label: "DIRECT".to_owned(),
            kind: "direct".to_owned(),
            enabled: true,
        }
    }

    pub fn reject() -> Self {
        Self {
            outbound_id: None,
            group_id: None,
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
    ports: Option<(u16, u16)>,
    rule_set: Option<String>,
    process_name: Option<String>,
    process_path: Option<String>,
    no_resolve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRuleSet {
    pub id: String,
    pub kind: GatewayRuleSetKind,
    domains: Vec<String>,
    cidrs: Vec<Cidr>,
}

impl CompiledRuleSet {
    pub fn contains_domain(&self, host: &str) -> bool {
        self.kind == GatewayRuleSetKind::Domain
            && self
                .domains
                .iter()
                .any(|suffix| host_matches_suffix(host, suffix))
    }

    pub fn contains_ip(&self, address: IpAddr) -> bool {
        self.kind == GatewayRuleSetKind::IpCidr
            && self.cidrs.iter().any(|cidr| cidr.contains(address))
    }

    pub fn is_used_for_dns(&self) -> bool {
        self.kind == GatewayRuleSetKind::IpCidr && !self.cidrs.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledGroup {
    pub id: String,
    pub name: String,
    pub kind: GatewayGroupKind,
    pub members: Vec<String>,
    pub selected: Option<String>,
    pub interval_seconds: u32,
    pub timeout_ms: u32,
    pub tolerance_ms: u32,
    pub cooldown_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledPolicy {
    pub mode: GatewayMode,
    pub rules: Vec<CompiledRule>,
    pub default: CompiledRule,
    pub global: CompiledTarget,
    pub rule_sets: BTreeMap<String, CompiledRuleSet>,
    pub groups: BTreeMap<String, CompiledGroup>,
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

fn compile_rule_sets(
    rule_sets: &[GatewayRuleSetConfig],
) -> Result<BTreeMap<String, CompiledRuleSet>, MeshError> {
    if rule_sets.len() > MAX_RULE_SETS {
        return Err(invalid("最多只能配置 64 个规则集"));
    }
    let mut compiled = BTreeMap::new();
    for set in rule_sets {
        valid_rule_id(&set.id).map_err(|_| invalid("规则集 id 无效"))?;
        if compiled.contains_key(&set.id) {
            return Err(invalid("规则集 id 重复"));
        }
        if set.entries.len() > MAX_RULE_SET_ENTRIES {
            return Err(invalid("规则集条目过多"));
        }
        let mut domains = Vec::new();
        let mut cidrs = Vec::new();
        for entry in &set.entries {
            match set.kind {
                GatewayRuleSetKind::Domain => {
                    domains.push(normalize_domain(entry, true)?);
                }
                GatewayRuleSetKind::IpCidr => {
                    cidrs.push(Cidr::parse(entry)?);
                }
            }
        }
        compiled.insert(
            set.id.clone(),
            CompiledRuleSet {
                id: set.id.clone(),
                kind: set.kind,
                domains,
                cidrs,
            },
        );
    }
    Ok(compiled)
}

fn compile_groups(
    groups: &[GatewayGroupConfig],
    outbounds: &[CompiledOutbound],
) -> Result<BTreeMap<String, CompiledGroup>, MeshError> {
    if groups.len() > MAX_GROUPS {
        return Err(invalid("最多只能配置 64 个策略组"));
    }
    let outbound_ids: BTreeSet<String> = outbounds.iter().map(|item| item.id.clone()).collect();
    let group_ids: BTreeSet<String> = groups.iter().map(|group| group.id.clone()).collect();
    let mut compiled = BTreeMap::new();
    for group in groups {
        valid_rule_id(&group.id).map_err(|_| invalid("策略组 id 无效"))?;
        if group.name.trim().is_empty()
            || group.name.chars().count() > 64
            || group.name.chars().any(char::is_control)
        {
            return Err(invalid("策略组名称需为 1..=64 个字符"));
        }
        if compiled.contains_key(&group.id) {
            return Err(invalid("策略组 id 重复"));
        }
        if group.members.is_empty() || group.members.len() > 512 {
            return Err(invalid("策略组至少需要一个成员且不超过 512 个"));
        }
        if group.interval_seconds == 0 || group.interval_seconds > 86_400 {
            return Err(invalid("策略组探测间隔需为 1..=86400 秒"));
        }
        if group.timeout_ms < 100 || group.timeout_ms > 60_000 {
            return Err(invalid("策略组探测超时需为 100..=60000 毫秒"));
        }
        let mut seen_members = BTreeSet::new();
        for member in &group.members {
            if !seen_members.insert(member.clone()) {
                return Err(invalid("策略组成员重复"));
            }
            let valid = member == "direct"
                || member == "reject"
                || outbound_ids.contains(member)
                || group_ids.contains(member);
            if !valid {
                return Err(invalid(format!("策略组成员 {member} 不存在")));
            }
        }
        if let Some(selected) = &group.selected {
            if !seen_members.contains(selected) {
                return Err(invalid("策略组当前选择不在成员列表中"));
            }
        }
        compiled.insert(
            group.id.clone(),
            CompiledGroup {
                id: group.id.clone(),
                name: group.name.clone(),
                kind: group.kind,
                members: group.members.clone(),
                selected: group.selected.clone(),
                interval_seconds: group.interval_seconds,
                timeout_ms: group.timeout_ms,
                tolerance_ms: group.tolerance_ms,
                cooldown_seconds: group.cooldown_seconds,
            },
        );
    }
    // Cycle detection over nested groups.
    for group in groups {
        let mut visiting = BTreeSet::new();
        if !group_acyclic(
            &groups
                .iter()
                .map(|g| (g.id.clone(), g.members.clone()))
                .collect(),
            &group.id,
            &mut visiting,
        ) {
            return Err(invalid("策略组存在循环引用"));
        }
    }
    Ok(compiled)
}

fn group_acyclic(
    members_by_id: &BTreeMap<String, Vec<String>>,
    group_id: &str,
    visiting: &mut BTreeSet<String>,
) -> bool {
    if !visiting.insert(group_id.to_owned()) {
        return false;
    }
    if let Some(members) = members_by_id.get(group_id) {
        for member in members {
            if members_by_id.contains_key(member) && !group_acyclic(members_by_id, member, visiting)
            {
                return false;
            }
        }
    }
    visiting.remove(group_id);
    true
}

impl CompiledPolicy {
    pub fn compile(
        mode: GatewayMode,
        rules: &[GatewayRuleConfig],
        default_target: &RuleTarget,
        default_outbound: Option<&str>,
        outbounds: &[CompiledOutbound],
    ) -> Result<Self, MeshError> {
        Self::compile_with_extensions(
            mode,
            rules,
            default_target,
            default_outbound,
            outbounds,
            &[],
            &[],
        )
    }

    pub fn compile_with_extensions(
        mode: GatewayMode,
        rules: &[GatewayRuleConfig],
        default_target: &RuleTarget,
        default_outbound: Option<&str>,
        outbounds: &[CompiledOutbound],
        rule_sets: &[GatewayRuleSetConfig],
        groups: &[GatewayGroupConfig],
    ) -> Result<Self, MeshError> {
        let ids: BTreeSet<String> = outbounds.iter().map(|item| item.id.clone()).collect();
        if rules.len() > MAX_RULES {
            return Err(invalid(format!("最多只能配置 {MAX_RULES} 条规则")));
        }
        let compiled_sets = compile_rule_sets(rule_sets)?;
        let compiled_groups = compile_groups(groups, outbounds)?;
        let group_ids: BTreeSet<String> = compiled_groups.keys().cloned().collect();
        let default_exit = match default_outbound {
            None => CompiledTarget::direct(),
            Some(id) => outbound_target(outbounds, id, true)?,
        };
        let global = default_exit.clone();
        let mut compiled = Vec::with_capacity(rules.len());
        let mut seen = BTreeSet::new();
        for rule in rules {
            rule.validate(&ids)?;
            validate_target_with_groups(&rule.target, &ids, &group_ids)?;
            if matches!(rule.id.as_str(), DEFAULT_RULE_ID | MODE_RULE_ID) {
                return Err(invalid("规则 id 使用了保留名称"));
            }
            if !seen.insert(rule.id.clone()) {
                return Err(invalid("规则 id 重复"));
            }
            let normalized = rule.normalized_value()?;
            let target = resolve_target(&rule.target, outbounds, &default_exit, &compiled_groups)?;
            let (domain, cidr, ports, rule_set, process_name, process_path) = match rule.kind {
                GatewayRuleKind::Domain
                | GatewayRuleKind::DomainSuffix
                | GatewayRuleKind::DomainKeyword => {
                    (Some(normalized.clone()), None, None, None, None, None)
                }
                GatewayRuleKind::IpCidr => (
                    None,
                    Some(Cidr::parse(&normalized).expect("normalized CIDR parses")),
                    None,
                    None,
                    None,
                    None,
                ),
                GatewayRuleKind::Port => (
                    None,
                    None,
                    Some(parse_port_range(&normalized)?),
                    None,
                    None,
                    None,
                ),
                GatewayRuleKind::RuleSet => {
                    if !compiled_sets.contains_key(&normalized) {
                        return Err(invalid("规则引用的规则集不存在"));
                    }
                    (None, None, None, Some(normalized.clone()), None, None)
                }
                GatewayRuleKind::ProcessName => {
                    (None, None, None, None, Some(normalized.clone()), None)
                }
                GatewayRuleKind::ProcessPath => {
                    (None, None, None, None, None, Some(normalized.clone()))
                }
            };
            compiled.push(CompiledRule {
                id: rule.id.clone(),
                kind: Some(rule.kind),
                value: normalized.clone(),
                label: format!("{} {}", rule.kind.wire_label(), normalized),
                target,
                domain,
                cidr,
                ports,
                rule_set,
                process_name,
                process_path,
                no_resolve: rule.no_resolve,
            });
        }
        validate_target_with_groups(default_target, &ids, &group_ids)?;
        let default = CompiledRule {
            id: DEFAULT_RULE_ID.to_owned(),
            kind: None,
            value: String::new(),
            label: "默认规则".to_owned(),
            target: resolve_target(default_target, outbounds, &default_exit, &compiled_groups)?,
            domain: None,
            cidr: None,
            ports: None,
            rule_set: None,
            process_name: None,
            process_path: None,
            no_resolve: false,
        };
        Ok(Self {
            mode,
            rules: compiled,
            default,
            global,
            rule_sets: compiled_sets,
            groups: compiled_groups,
        })
    }

    /// True when evaluating this policy can match a PROCESS-NAME/PROCESS-PATH
    /// rule. Local ingress routing uses this to avoid spawning a process
    /// lookup for every connection when no rule depends on process identity.
    pub fn uses_process_identity(&self) -> bool {
        self.mode == GatewayMode::Rule
            && self.rules.iter().any(|rule| {
                matches!(
                    rule.kind,
                    Some(GatewayRuleKind::ProcessName | GatewayRuleKind::ProcessPath)
                )
            })
    }

    /// Decide one target. `resolved` must contain the local DNS answers when
    /// the caller has already resolved the hostname for CIDR matching.
    pub fn decide(&self, target: &ProxyTarget, resolved: &[IpAddr]) -> PolicyDecision {
        self.decide_with_process(target, resolved, &[])
    }

    /// Decide one target with the observed local process names for the
    /// connection. `PROCESS-NAME` rules match when any observed name equals
    /// the configured process name; an unknown process never matches.
    pub fn decide_with_process(
        &self,
        target: &ProxyTarget,
        resolved: &[IpAddr],
        process_names: &[String],
    ) -> PolicyDecision {
        self.decide_with_identity(target, resolved, process_names, &[])
    }

    /// Decide one target with the observed local process names and executable
    /// paths. `PROCESS-NAME` matches names; `PROCESS-PATH` matches the exact
    /// executable path. Unknown process identity never matches a process rule.
    pub fn decide_with_identity(
        &self,
        target: &ProxyTarget,
        resolved: &[IpAddr],
        process_names: &[String],
        process_paths: &[String],
    ) -> PolicyDecision {
        self.decide_with_identity_inner(target, resolved, process_names, process_paths, true)
    }

    /// Classification for the DNS ingress: IP-CIDR rules without `no-resolve`
    /// are skipped for hostname targets instead of asking for DNS.
    pub fn decide_with_identity_for_dns(
        &self,
        target: &ProxyTarget,
        resolved: &[IpAddr],
        process_names: &[String],
        process_paths: &[String],
    ) -> PolicyDecision {
        self.decide_with_identity_inner(target, resolved, process_names, process_paths, false)
    }

    fn decide_with_identity_inner(
        &self,
        target: &ProxyTarget,
        resolved: &[IpAddr],
        process_names: &[String],
        process_paths: &[String],
        allow_dns: bool,
    ) -> PolicyDecision {
        let host = normalize_host(&target.host);
        let literal = host.parse::<IpAddr>().ok();
        for rule in &self.rules {
            if self.mode != GatewayMode::Rule && !rule.target.is_reject() {
                continue;
            }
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
                    if literal.is_none() && (rule.no_resolve || !allow_dns) {
                        false
                    } else {
                        let cidr = rule.cidr.expect("compiled CIDR rule has a CIDR");
                        match literal {
                            Some(address) => cidr.contains(address),
                            None => {
                                if resolved.is_empty() {
                                    if allow_dns {
                                        return PolicyDecision::NeedDns;
                                    }
                                    false
                                } else {
                                    resolved
                                        .iter()
                                        .copied()
                                        .any(|address| cidr.contains(address))
                                }
                            }
                        }
                    }
                }
                Some(GatewayRuleKind::DomainKeyword) => {
                    literal.is_none()
                        && rule
                            .domain
                            .as_deref()
                            .map(|keyword| host.contains(keyword))
                            .unwrap_or(false)
                }
                Some(GatewayRuleKind::Port) => rule
                    .ports
                    .map(|(start, end)| target.port >= start && target.port <= end)
                    .unwrap_or(false),
                Some(GatewayRuleKind::RuleSet) => {
                    match rule
                        .rule_set
                        .as_deref()
                        .and_then(|id| self.rule_sets.get(id))
                    {
                        Some(set) => match set.kind {
                            GatewayRuleSetKind::Domain => {
                                literal.is_none() && set.contains_domain(&host)
                            }
                            GatewayRuleSetKind::IpCidr => {
                                if literal.is_none() && (rule.no_resolve || !allow_dns) {
                                    false
                                } else {
                                    match literal {
                                        Some(address) => set.contains_ip(address),
                                        None => {
                                            if resolved.is_empty() {
                                                if allow_dns {
                                                    return PolicyDecision::NeedDns;
                                                }
                                                false
                                            } else {
                                                resolved
                                                    .iter()
                                                    .copied()
                                                    .any(|address| set.contains_ip(address))
                                            }
                                        }
                                    }
                                }
                            }
                        },
                        None => false,
                    }
                }
                Some(GatewayRuleKind::ProcessName) => rule
                    .process_name
                    .as_deref()
                    .is_some_and(|name| process_names.iter().any(|observed| observed == name)),
                Some(GatewayRuleKind::ProcessPath) => rule
                    .process_path
                    .as_deref()
                    .is_some_and(|path| process_paths.iter().any(|observed| observed == path)),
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
        group_id: None,
        label: outbound.label.clone(),
        kind: outbound.kind.clone(),
        enabled: outbound.enabled,
    })
}

fn group_target(
    groups: &BTreeMap<String, CompiledGroup>,
    id: &str,
) -> Result<CompiledTarget, MeshError> {
    let group = groups
        .get(id)
        .ok_or_else(|| invalid("规则引用的策略组不存在"))?;
    Ok(CompiledTarget {
        outbound_id: None,
        group_id: Some(group.id.clone()),
        label: group.name.clone(),
        kind: "group".to_owned(),
        enabled: true,
    })
}

fn resolve_target(
    target: &RuleTarget,
    outbounds: &[CompiledOutbound],
    default_exit: &CompiledTarget,
    groups: &BTreeMap<String, CompiledGroup>,
) -> Result<CompiledTarget, MeshError> {
    match target {
        RuleTarget::Direct => Ok(CompiledTarget::direct()),
        RuleTarget::Reject => Ok(CompiledTarget::reject()),
        RuleTarget::DefaultExit => Ok(default_exit.clone()),
        RuleTarget::Outbound { id } => outbound_target(outbounds, id, false),
        RuleTarget::Group { id } => group_target(groups, id),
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
            no_resolve: false,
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
    fn global_and_direct_modes_honor_explicit_reject() {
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
                if target.is_reject()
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
            PolicyDecision::Matched { ref target, .. } if target.is_reject()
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

    #[test]
    fn keyword_port_and_rule_set_rules_decide() {
        let sets = vec![
            GatewayRuleSetConfig {
                id: "ads".to_owned(),
                kind: GatewayRuleSetKind::Domain,
                entries: vec!["ad.example".to_owned(), "tracker.test".to_owned()],
            },
            GatewayRuleSetConfig {
                id: "private".to_owned(),
                kind: GatewayRuleSetKind::IpCidr,
                entries: vec!["10.0.0.0/8".to_owned()],
            },
        ];
        let policy = CompiledPolicy::compile_with_extensions(
            GatewayMode::Rule,
            &[
                rule(
                    "kw",
                    GatewayRuleKind::DomainKeyword,
                    "ads",
                    RuleTarget::Reject,
                ),
                rule(
                    "port",
                    GatewayRuleKind::Port,
                    "8000-8080",
                    RuleTarget::Direct,
                ),
                rule("rs", GatewayRuleKind::RuleSet, "ads", RuleTarget::Reject),
                rule(
                    "ips",
                    GatewayRuleKind::RuleSet,
                    "private",
                    RuleTarget::Reject,
                ),
            ],
            &RuleTarget::Direct,
            None,
            &outbounds(),
            &sets,
            &[],
        )
        .unwrap();
        // Domain keyword matches a substring of the host.
        assert!(matches!(
            policy.decide(&target("cdn.my-ads-host.test"), &[]),
            PolicyDecision::Matched { ref rule_id, ref target, .. } if rule_id == "kw" && target.is_reject()
        ));
        // Port rule matches the target port.
        let port_target = ProxyTarget::new("example.org", 8080).unwrap();
        assert!(matches!(
            policy.decide(&port_target, &[]),
            PolicyDecision::Matched { ref rule_id, ref target, .. } if rule_id == "port" && target.is_direct()
        ));
        // Domain rule set matches suffixes.
        assert!(matches!(
            policy.decide(&target("x.tracker.test"), &[]),
            PolicyDecision::Matched { ref rule_id, ref target, .. } if rule_id == "rs" && target.is_reject()
        ));
        // IP rule set needs DNS for hostnames, then matches resolved addresses.
        let internal = ProxyTarget::new("internal.example", 443).unwrap();
        assert_eq!(policy.decide(&internal, &[]), PolicyDecision::NeedDns);
        assert!(matches!(
            policy.decide(&internal, &["10.1.2.3".parse().unwrap()]),
            PolicyDecision::Matched { ref rule_id, ref target, .. } if rule_id == "ips" && target.is_reject()
        ));
        assert!(matches!(
            policy.decide(&target("203.0.113.5"), &[]),
            PolicyDecision::Matched { ref rule_id, .. } if rule_id == DEFAULT_RULE_ID
        ));
    }

    #[test]
    fn rule_set_reference_and_group_cycles_are_rejected() {
        let missing = CompiledPolicy::compile_with_extensions(
            GatewayMode::Rule,
            &[rule(
                "r",
                GatewayRuleKind::RuleSet,
                "nope",
                RuleTarget::Direct,
            )],
            &RuleTarget::Direct,
            None,
            &outbounds(),
            &[],
            &[],
        );
        assert!(missing.is_err());

        let groups = vec![
            GatewayGroupConfig {
                id: "g1".to_owned(),
                name: "A".to_owned(),
                kind: GatewayGroupKind::Select,
                members: vec!["g2".to_owned()],
                selected: None,
                interval_seconds: 300,
                timeout_ms: 4000,
                tolerance_ms: 50,
                cooldown_seconds: 60,
            },
            GatewayGroupConfig {
                id: "g2".to_owned(),
                name: "B".to_owned(),
                kind: GatewayGroupKind::Fallback,
                members: vec!["ob_a".to_owned(), "g1".to_owned()],
                selected: None,
                interval_seconds: 300,
                timeout_ms: 4000,
                tolerance_ms: 50,
                cooldown_seconds: 60,
            },
        ];
        let cycle = CompiledPolicy::compile_with_extensions(
            GatewayMode::Rule,
            &[],
            &RuleTarget::Group {
                id: "g1".to_owned(),
            },
            None,
            &outbounds(),
            &[],
            &groups,
        );
        assert!(cycle.is_err());

        let mut fixed = groups;
        fixed[1].members = vec!["ob_a".to_owned(), "ob_b".to_owned()];
        let compiled = CompiledPolicy::compile_with_extensions(
            GatewayMode::Rule,
            &[rule(
                "r",
                GatewayRuleKind::DomainSuffix,
                "example.com",
                RuleTarget::Group {
                    id: "g1".to_owned(),
                },
            )],
            &RuleTarget::Group {
                id: "g1".to_owned(),
            },
            None,
            &outbounds(),
            &[],
            &fixed,
        )
        .unwrap();
        match compiled.decide(&target("www.example.com"), &[]) {
            PolicyDecision::Matched { target, .. } => {
                assert_eq!(target.group_id.as_deref(), Some("g1"));
                assert_eq!(target.label, "A");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn process_name_rule_matches_in_order_and_never_matches_unknown_process() {
        let compiled = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[
                rule(
                    "p1",
                    GatewayRuleKind::ProcessName,
                    "curl",
                    RuleTarget::Reject,
                ),
                rule(
                    "d1",
                    GatewayRuleKind::DomainSuffix,
                    "example.com",
                    RuleTarget::Direct,
                ),
            ],
            &RuleTarget::DefaultExit,
            None,
            &outbounds(),
        )
        .unwrap();
        let target = target("api.example.com");
        assert_eq!(
            compiled.decide_with_process(&target, &[], &["Safari".to_owned()]),
            compiled.decide(&target, &[]),
        );
        match compiled.decide_with_process(&target, &[], &["curl".to_owned()]) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, "p1"),
            other => panic!("unexpected decision {other:?}"),
        }
        // A process-name rule placed after a matching domain rule keeps the
        // original first-match order.
        let ordered = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[
                rule(
                    "d1",
                    GatewayRuleKind::DomainSuffix,
                    "example.com",
                    RuleTarget::Direct,
                ),
                rule(
                    "p1",
                    GatewayRuleKind::ProcessName,
                    "curl",
                    RuleTarget::Reject,
                ),
            ],
            &RuleTarget::DefaultExit,
            None,
            &outbounds(),
        )
        .unwrap();
        match ordered.decide_with_process(&target, &[], &["curl".to_owned()]) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, "d1"),
            other => panic!("unexpected decision {other:?}"),
        }
    }

    #[test]
    fn process_path_rule_matches_the_exact_executable_path_only() {
        let compiled = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[rule(
                "path1",
                GatewayRuleKind::ProcessPath,
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                RuleTarget::Reject,
            )],
            &RuleTarget::Direct,
            None,
            &outbounds(),
        )
        .unwrap();
        let target = target("example.com");
        let chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".to_owned();
        match compiled.decide_with_identity(&target, &[], &[], std::slice::from_ref(&chrome)) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, "path1"),
            other => panic!("unexpected decision {other:?}"),
        }
        // Same basename under another path, or an unknown identity, never
        // matches.
        let helper = "/Applications/Google Chrome.app/Contents/Frameworks/Helper".to_owned();
        match compiled.decide_with_identity(&target, &[], &[], &[helper]) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, DEFAULT_RULE_ID),
            other => panic!("unexpected decision {other:?}"),
        }
        match compiled.decide(&target, &[]) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, DEFAULT_RULE_ID),
            other => panic!("unexpected decision {other:?}"),
        }
    }

    #[test]
    fn no_resolve_skips_ip_rules_for_domains_without_asking_for_dns() {
        let mut skip_ip = rule(
            "ip1",
            GatewayRuleKind::IpCidr,
            "203.0.113.0/24",
            RuleTarget::Reject,
        );
        skip_ip.no_resolve = true;
        let compiled = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[
                skip_ip,
                rule(
                    "d1",
                    GatewayRuleKind::DomainSuffix,
                    "example.com",
                    RuleTarget::Direct,
                ),
            ],
            &RuleTarget::DefaultExit,
            None,
            &outbounds(),
        )
        .unwrap();
        match compiled.decide(&target("www.example.com"), &[]) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, "d1"),
            other => panic!("unexpected decision {other:?}"),
        }
        // Literal IP targets still match the no-resolve rule.
        match compiled.decide(&target("203.0.113.10"), &[]) {
            PolicyDecision::Matched { rule_id, .. } => assert_eq!(rule_id, "ip1"),
            other => panic!("unexpected decision {other:?}"),
        }
        // Without no-resolve the same rule asks for DNS resolution instead of
        // silently skipping the IP rule.
        let dns_rule = rule(
            "ip2",
            GatewayRuleKind::IpCidr,
            "203.0.113.0/24",
            RuleTarget::Reject,
        );
        let compiled = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[
                dns_rule,
                rule(
                    "d1",
                    GatewayRuleKind::DomainSuffix,
                    "example.com",
                    RuleTarget::Direct,
                ),
            ],
            &RuleTarget::DefaultExit,
            None,
            &outbounds(),
        )
        .unwrap();
        assert_eq!(
            compiled.decide(&target("www.example.com"), &[]),
            PolicyDecision::NeedDns
        );
    }
}
