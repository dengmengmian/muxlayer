//! Native network configuration model (versioned).
//!
//! The native configuration is the single authoritative source of user
//! intent. External formats (Clash YAML, subscriptions, proxy URIs) are
//! converted into this model and never executed directly. Every object carries
//! a stable id that survives renames and subscription refreshes.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::util::now_ms;

pub const CONFIG_VERSION: u32 = 1;
pub const MAX_NODES: usize = 256;
pub const MAX_GROUPS: usize = 64;
pub const MAX_RULES: usize = 8192;
pub const MAX_RULE_SETS: usize = 64;
pub const MAX_RULE_SET_ENTRIES: usize = 50_000;
pub const MAX_APP_POLICIES: usize = 256;
pub const MAX_SUBSCRIPTIONS: usize = 64;
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_RULE_VALUE_LEN: usize = 256;
/// Executable paths are longer than domain rules (macOS app bundles are deep).
pub const MAX_PROCESS_PATH_LEN: usize = 1024;
pub const MAX_PROBE_URL_LEN: usize = 512;
pub const MAX_ID_LEN: usize = 64;
pub const MAX_PORT: u16 = 65_535;

fn default_config_version() -> u32 {
    CONFIG_VERSION
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Info,
    Warning,
    Blocking,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigIssue {
    pub severity: IssueSeverity,
    pub code: String,
    pub field: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_id: Option<String>,
}

impl ConfigIssue {
    pub fn blocking(
        code: impl Into<String>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: IssueSeverity::Blocking,
            code: code.into(),
            field: field.into(),
            message: message.into(),
            related_id: None,
        }
    }

    pub fn warning(
        code: impl Into<String>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: IssueSeverity::Warning,
            code: code.into(),
            field: field.into(),
            message: message.into(),
            related_id: None,
        }
    }

    pub fn info(
        code: impl Into<String>,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: IssueSeverity::Info,
            code: code.into(),
            field: field.into(),
            message: message.into(),
            related_id: None,
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.related_id = Some(id.into());
        self
    }

    pub fn is_blocking(&self) -> bool {
        self.severity == IssueSeverity::Blocking
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeConfig {
    #[serde(default = "default_config_version")]
    pub version: u32,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
}

impl Default for NativeConfig {
    fn default() -> Self {
        let profile = Profile::default();
        Self {
            version: CONFIG_VERSION,
            active_profile: Some(profile.id.clone()),
            profiles: vec![profile],
        }
    }
}

impl NativeConfig {
    pub fn open_default() -> Self {
        Self::default()
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn profile_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|profile| profile.id == id)
    }

    pub fn active(&self) -> Option<&Profile> {
        self.active_profile
            .as_deref()
            .and_then(|id| self.profile(id))
            .or_else(|| self.profiles.first())
    }

    pub fn active_mut(&mut self) -> Option<&mut Profile> {
        let id = self
            .active_profile
            .clone()
            .or_else(|| self.profiles.first().map(|profile| profile.id.clone()))?;
        self.profile_mut(&id)
    }

    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        if self.version != CONFIG_VERSION {
            issues.push(ConfigIssue::blocking(
                "config_version_unsupported",
                "version",
                format!(
                    "配置版本 {} 不受支持（当前支持 {}）",
                    self.version, CONFIG_VERSION
                ),
            ));
        }
        if self.profiles.is_empty() {
            issues.push(ConfigIssue::blocking(
                "no_profile",
                "profiles",
                "至少需要一份网络配置",
            ));
        }
        if self.profiles.len() > 64 {
            issues.push(ConfigIssue::blocking(
                "too_many_profiles",
                "profiles",
                "最多只能保存 64 份网络配置",
            ));
        }
        let mut seen = BTreeSet::new();
        for profile in &self.profiles {
            if !valid_id(&profile.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_profile_id",
                    "profiles",
                    "配置 id 格式无效",
                ));
            }
            if !seen.insert(profile.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_profile_id",
                    "profiles",
                    "配置 id 重复",
                ));
            }
            issues.extend(profile.validate());
        }
        if let Some(active) = &self.active_profile {
            if !self.profiles.iter().any(|profile| &profile.id == active) {
                issues.push(ConfigIssue::blocking(
                    "active_profile_missing",
                    "active_profile",
                    "当前激活的配置不存在",
                ));
            }
        }
        issues
    }

    pub fn blocking_issues(&self) -> Vec<ConfigIssue> {
        self.validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiProviderRoute {
    pub provider_id: String,
    /// Provider upstream host (for example `api.anthropic.com`).
    pub host: String,
    pub target: Target,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiAgentRoute {
    /// Trusted client/agent identifier derived by Model Gateway (for example
    /// the detected client name). Never taken from a request body field.
    pub agent_id: String,
    pub target: Target,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AiRoutingConfig {
    /// Route Model Gateway upstream requests through the Network Gateway AI
    /// ingress (loopback shim only; no TUN, no system proxy, no MITM).
    #[serde(default)]
    pub enabled: bool,
    /// Provider-specific exits (by upstream host). Unlisted hosts inherit the
    /// global smart-routing rules (domestic direct / foreign proxy).
    #[serde(default)]
    pub providers: Vec<AiProviderRoute>,
    /// Agent policies reserve scope for the dedicated Model Gateway client;
    /// they are stored and validated but M1 routes by provider host + global
    /// rules.
    #[serde(default)]
    pub agents: Vec<AiAgentRoute>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default = "default_revision")]
    pub revision: u64,
    #[serde(default)]
    pub nodes: Vec<ProxyNode>,
    #[serde(default)]
    pub groups: Vec<ProxyGroup>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub rule_sets: Vec<RuleSet>,
    #[serde(default)]
    pub app_policies: Vec<AppPolicy>,
    #[serde(default)]
    pub dns: DnsConfig,
    #[serde(default)]
    pub inbound: InboundConfig,
    #[serde(default)]
    pub capture: CapturePolicy,
    #[serde(default)]
    pub coexistence: CoexistencePolicy,
    #[serde(default)]
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub ai_routing: AiRoutingConfig,
    /// Warnings/compatibility notes recorded by an importer. Blocking issues
    /// prevent activation; warnings stay visible for auditability.
    #[serde(default)]
    pub import_issues: Vec<ConfigIssue>,
}

fn default_revision() -> u64 {
    1
}

impl Default for Profile {
    fn default() -> Self {
        let now = now_ms();
        Self {
            id: "default".to_owned(),
            name: "默认配置".to_owned(),
            created_at_ms: now,
            updated_at_ms: now,
            revision: 1,
            nodes: Vec::new(),
            groups: Vec::new(),
            rules: Vec::new(),
            rule_sets: Vec::new(),
            app_policies: Vec::new(),
            dns: DnsConfig::default(),
            inbound: InboundConfig::default(),
            capture: CapturePolicy::default(),
            coexistence: CoexistencePolicy::default(),
            runtime: RuntimeConfig::default(),
            subscriptions: Vec::new(),
            ai_routing: AiRoutingConfig::default(),
            import_issues: Vec::new(),
        }
    }
}

impl Profile {
    pub fn node(&self, id: &str) -> Option<&ProxyNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut ProxyNode> {
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    pub fn group(&self, id: &str) -> Option<&ProxyGroup> {
        self.groups.iter().find(|group| group.id == id)
    }

    pub fn rule_set(&self, id: &str) -> Option<&RuleSet> {
        self.rule_sets.iter().find(|set| set.id == id)
    }

    pub fn app_policy(&self, id: &str) -> Option<&AppPolicy> {
        self.app_policies.iter().find(|policy| policy.id == id)
    }

    pub fn app_policy_by_identity(&self, identity_key: &str) -> Option<&AppPolicy> {
        self.app_policies
            .iter()
            .find(|policy| policy.identity_key == identity_key)
    }

    pub fn subscription(&self, id: &str) -> Option<&Subscription> {
        self.subscriptions.iter().find(|sub| sub.id == id)
    }

    /// All node ids a target can resolve to. `None` when the target is invalid.
    pub fn resolve_target_nodes(&self, target: &Target) -> Option<Vec<String>> {
        match target {
            Target::Direct | Target::Reject => Some(Vec::new()),
            Target::Outbound { id } => {
                if self.nodes.iter().any(|node| &node.id == id) {
                    Some(vec![id.clone()])
                } else {
                    None
                }
            }
            Target::Group { id } => {
                let mut collected = Vec::new();
                let mut visiting = BTreeSet::new();
                self.collect_group_nodes(id, &mut visiting, &mut collected)?;
                Some(collected)
            }
        }
    }

    fn collect_group_nodes(
        &self,
        group_id: &str,
        visiting: &mut BTreeSet<String>,
        out: &mut Vec<String>,
    ) -> Option<()> {
        if !visiting.insert(group_id.to_owned()) {
            return None;
        }
        let group = self.group(group_id)?;
        for member in &group.members {
            if let Some(rest) = member.strip_prefix("node:") {
                if self.nodes.iter().any(|node| node.id == rest) {
                    out.push(rest.to_owned());
                } else {
                    return None;
                }
            } else if let Some(rest) = member.strip_prefix("group:") {
                self.collect_group_nodes(rest, visiting, out)?;
            } else if self.nodes.iter().any(|node| node.id == *member) {
                out.push(member.clone());
            } else if self.group(member).is_some() {
                self.collect_group_nodes(member, visiting, out)?;
            } else if member == "direct" || member == "reject" {
                // Valid special members, not nodes.
            } else {
                return None;
            }
        }
        visiting.remove(group_id);
        Some(())
    }

    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        if !valid_id(&self.id) {
            issues.push(ConfigIssue::blocking(
                "invalid_profile_id",
                format!("profiles[{}].id", self.id),
                "配置 id 格式无效",
            ));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > MAX_NAME_LEN {
            issues.push(ConfigIssue::blocking(
                "invalid_profile_name",
                format!("profiles[{}].name", self.id),
                "配置名称需为 1..=64 个字符",
            ));
        }
        if self.nodes.len() > MAX_NODES {
            issues.push(ConfigIssue::blocking(
                "too_many_nodes",
                "nodes",
                format!("最多只能配置 {MAX_NODES} 个节点"),
            ));
        }
        let mut node_ids = BTreeSet::new();
        let mut node_endpoints = BTreeSet::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let field = format!("nodes[{index}]");
            if !valid_id(&node.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_node_id",
                    format!("{field}.id"),
                    "节点 id 格式无效",
                ));
            }
            if !node_ids.insert(node.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_node_id",
                    format!("{field}.id"),
                    "节点 id 重复",
                ));
            }
            if node.label.trim().is_empty() || node.label.chars().count() > MAX_NAME_LEN {
                issues.push(ConfigIssue::blocking(
                    "invalid_node_label",
                    format!("{field}.label"),
                    "节点名称需为 1..=64 个字符",
                ));
            }
            if node.host.trim().is_empty()
                || node.host.len() > 253
                || node.host.chars().any(char::is_whitespace)
                || node.host.chars().any(char::is_control)
                || node.host.contains('/')
            {
                issues.push(ConfigIssue::blocking(
                    "invalid_node_host",
                    format!("{field}.host"),
                    "节点主机名无效",
                ));
            }
            if node.port == 0 {
                issues.push(ConfigIssue::blocking(
                    "invalid_node_port",
                    format!("{field}.port"),
                    "节点端口需为 1..=65535",
                ));
            }
            if let Some(sni) = &node.tls_sni {
                if sni.trim().is_empty()
                    || sni.len() > 253
                    || sni.chars().any(char::is_whitespace)
                    || sni.chars().any(char::is_control)
                    || sni.contains('/')
                {
                    issues.push(ConfigIssue::blocking(
                        "invalid_node_sni",
                        format!("{field}.tls_sni"),
                        "TLS SNI 无效",
                    ));
                }
            }
            if node.protocol == ProxyProtocol::Shadowsocks {
                match node.method.as_deref() {
                    Some(method) if !method.trim().is_empty() && method.len() <= 64 => {}
                    _ => issues.push(ConfigIssue::blocking(
                        "shadowsocks_method_missing",
                        format!("{field}.method"),
                        "Shadowsocks 节点需要加密方法",
                    )),
                }
            }
            if node.protocol.requires_secret()
                && node.secret_ref.as_deref().unwrap_or("").is_empty()
            {
                issues.push(ConfigIssue::blocking(
                    "node_secret_missing",
                    format!("{field}.secret_ref"),
                    "节点缺少凭据引用",
                ));
            }
            if !node_endpoints.insert((
                node.protocol.as_str(),
                node.host.to_ascii_lowercase(),
                node.port,
            )) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_node_endpoint",
                    format!("{field}.host"),
                    format!(
                        "节点 {} 与已有节点使用相同的协议与端点（{}:{}），已拒绝重复配置",
                        node.label, node.host, node.port
                    ),
                ));
            }
            if let Some(subscription_id) = &node.subscription_id {
                if !self
                    .subscriptions
                    .iter()
                    .any(|subscription| &subscription.id == subscription_id)
                {
                    issues.push(ConfigIssue::blocking(
                        "node_subscription_missing",
                        format!("{field}.subscription_id"),
                        "节点引用的订阅不存在",
                    ));
                }
            }
        }

        if self.groups.len() > MAX_GROUPS {
            issues.push(ConfigIssue::blocking(
                "too_many_groups",
                "groups",
                format!("最多只能配置 {MAX_GROUPS} 个策略组"),
            ));
        }
        let mut group_ids = BTreeSet::new();
        for (index, group) in self.groups.iter().enumerate() {
            let field = format!("groups[{index}]");
            if !valid_id(&group.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_group_id",
                    format!("{field}.id"),
                    "策略组 id 格式无效",
                ));
            }
            if !group_ids.insert(group.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_group_id",
                    format!("{field}.id"),
                    "策略组 id 重复",
                ));
            }
            if group.name.trim().is_empty() || group.name.chars().count() > MAX_NAME_LEN {
                issues.push(ConfigIssue::blocking(
                    "invalid_group_name",
                    format!("{field}.name"),
                    "策略组名称需为 1..=64 个字符",
                ));
            }
            if group.members.is_empty() {
                issues.push(ConfigIssue::blocking(
                    "empty_group",
                    format!("{field}.members"),
                    "策略组至少需要一个成员",
                ));
            }
            if group.members.len() > MAX_NODES + MAX_GROUPS {
                issues.push(ConfigIssue::blocking(
                    "too_many_members",
                    format!("{field}.members"),
                    "策略组成员过多",
                ));
            }
            let mut seen_members = BTreeSet::new();
            for member in &group.members {
                if !seen_members.insert(member.clone()) {
                    issues.push(ConfigIssue::blocking(
                        "duplicate_group_member",
                        format!("{field}.members"),
                        "策略组成员重复",
                    ));
                }
                if group_member_exists(self, member).is_none() {
                    issues.push(ConfigIssue::blocking(
                        "group_member_missing",
                        format!("{field}.members"),
                        format!("策略组成员 {member} 不存在"),
                    ));
                }
            }
            if let Some(selected) = &group.selected {
                if !group.members.iter().any(|member| member == selected) {
                    issues.push(ConfigIssue::blocking(
                        "group_selected_missing",
                        format!("{field}.selected"),
                        "策略组当前选择不在成员列表中",
                    ));
                }
            }
            if group.interval_seconds == 0 || group.interval_seconds > 86_400 {
                issues.push(ConfigIssue::blocking(
                    "invalid_group_interval",
                    format!("{field}.interval_seconds"),
                    "策略组探测间隔需为 1..=86400 秒",
                ));
            }
            if group.timeout_ms < 100 || group.timeout_ms > 60_000 {
                issues.push(ConfigIssue::blocking(
                    "invalid_group_timeout",
                    format!("{field}.timeout_ms"),
                    "策略组探测超时需为 100..=60000 毫秒",
                ));
            }
        }
        for (index, group) in self.groups.iter().enumerate() {
            let mut visiting = BTreeSet::new();
            if !group_has_no_cycle(self, &group.id, &mut visiting) {
                issues.push(ConfigIssue::blocking(
                    "group_cycle",
                    format!("groups[{index}]"),
                    "策略组存在循环引用",
                ));
            }
        }

        if self.rule_sets.len() > MAX_RULE_SETS {
            issues.push(ConfigIssue::blocking(
                "too_many_rule_sets",
                "rule_sets",
                format!("最多只能配置 {MAX_RULE_SETS} 个规则集"),
            ));
        }
        let mut rule_set_ids = BTreeSet::new();
        for (index, set) in self.rule_sets.iter().enumerate() {
            let field = format!("rule_sets[{index}]");
            if !valid_id(&set.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_rule_set_id",
                    format!("{field}.id"),
                    "规则集 id 格式无效",
                ));
            } else if crate::builtin::is_builtin_rule_set(&set.id) {
                issues.push(ConfigIssue::blocking(
                    "reserved_rule_set_id",
                    format!("{field}.id"),
                    "内置规则集 id 为保留名称，请改用其他名称",
                ));
            }
            if !rule_set_ids.insert(set.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_rule_set_id",
                    format!("{field}.id"),
                    "规则集 id 重复",
                ));
            }
            if set.name.trim().is_empty() || set.name.chars().count() > MAX_NAME_LEN {
                issues.push(ConfigIssue::blocking(
                    "invalid_rule_set_name",
                    format!("{field}.name"),
                    "规则集名称需为 1..=64 个字符",
                ));
            }
            if set.entries.len() > MAX_RULE_SET_ENTRIES {
                issues.push(ConfigIssue::blocking(
                    "rule_set_too_large",
                    format!("{field}.entries"),
                    "规则集条目过多",
                ));
            }
            for entry in &set.entries {
                let kind = match set.kind {
                    RuleSetKind::Domain => RuleKind::DomainSuffix,
                    RuleSetKind::IpCidr => RuleKind::IpCidr,
                };
                if normalize_rule_value(kind, entry).is_err() {
                    issues.push(ConfigIssue::blocking(
                        "invalid_rule_set_entry",
                        format!("{field}.entries"),
                        format!("规则集条目无效：{}", truncate_for_message(entry)),
                    ));
                    break;
                }
            }
        }

        if self.rules.len() > MAX_RULES {
            issues.push(ConfigIssue::blocking(
                "too_many_rules",
                "rules",
                format!("最多只能配置 {MAX_RULES} 条规则"),
            ));
        }
        let mut rule_ids = BTreeSet::new();
        issues.extend(validate_rules(&self.rules, "rules", &mut rule_ids, self));
        if let Target::Outbound { id } = &self.runtime.default_target {
            if !node_ids.contains(id) {
                issues.push(ConfigIssue::blocking(
                    "default_target_missing",
                    "runtime.default_target",
                    "默认出口节点不存在",
                ));
            }
        }
        if let Target::Group { id } = &self.runtime.default_target {
            if !group_ids.contains(id) {
                issues.push(ConfigIssue::blocking(
                    "default_target_missing",
                    "runtime.default_target",
                    "默认出口策略组不存在",
                ));
            }
        }
        if self.runtime.probe_target.trim().is_empty()
            || self.runtime.probe_target.len() > MAX_PROBE_URL_LEN
            || self.runtime.probe_target.chars().any(char::is_whitespace)
        {
            issues.push(ConfigIssue::blocking(
                "invalid_probe_target",
                "runtime.probe_target",
                "探测目标无效",
            ));
        }
        if self.runtime.probe_interval_seconds < 5 || self.runtime.probe_interval_seconds > 86_400 {
            issues.push(ConfigIssue::blocking(
                "invalid_probe_interval",
                "runtime.probe_interval_seconds",
                "探测间隔需为 5..=86400 秒",
            ));
        }

        if self.app_policies.len() > MAX_APP_POLICIES {
            issues.push(ConfigIssue::blocking(
                "too_many_app_policies",
                "app_policies",
                format!("最多只能配置 {MAX_APP_POLICIES} 个应用策略"),
            ));
        }
        let mut policy_ids = BTreeSet::new();
        let mut identities = BTreeSet::new();
        for (index, policy) in self.app_policies.iter().enumerate() {
            let field = format!("app_policies[{index}]");
            if !valid_id(&policy.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_app_policy_id",
                    format!("{field}.id"),
                    "应用策略 id 格式无效",
                ));
            }
            if !policy_ids.insert(policy.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_app_policy_id",
                    format!("{field}.id"),
                    "应用策略 id 重复",
                ));
            }
            if !valid_identity_key(&policy.identity_key) {
                issues.push(ConfigIssue::blocking(
                    "invalid_app_identity",
                    format!("{field}.identity_key"),
                    "应用身份键无效",
                ));
            }
            if !identities.insert(policy.identity_key.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_app_identity",
                    format!("{field}.identity_key"),
                    "同一应用身份只能绑定一条策略",
                ));
            }
            if policy.label.trim().is_empty() || policy.label.chars().count() > MAX_NAME_LEN {
                issues.push(ConfigIssue::blocking(
                    "invalid_app_label",
                    format!("{field}.label"),
                    "应用显示名称需为 1..=64 个字符",
                ));
            }
            match policy.mode {
                AppPolicyMode::Fixed if policy.target.is_none() => {
                    issues.push(ConfigIssue::blocking(
                        "app_policy_target_missing",
                        format!("{field}.target"),
                        "固定出口策略必须指定出口",
                    ));
                }
                AppPolicyMode::Custom
                    if policy.rules.is_empty() && policy.route_after_rules.is_none() =>
                {
                    issues.push(ConfigIssue::blocking(
                        "app_policy_custom_empty",
                        format!("{field}.rules"),
                        "自定义分流策略至少需要一条规则或回退出口",
                    ));
                }
                _ => {}
            }
            if let Some(target) = &policy.target {
                issues.extend(validate_target(
                    target,
                    &node_ids,
                    &group_ids,
                    field.clone(),
                ));
                if policy.mode != AppPolicyMode::Fixed && policy.mode != AppPolicyMode::Custom {
                    issues.push(ConfigIssue::blocking(
                        "app_policy_target_unexpected",
                        format!("{field}.target"),
                        "该应用策略模式不应设置固定出口",
                    ));
                }
            }
            if let Some(target) = &policy.route_after_rules {
                issues.extend(validate_target(
                    target,
                    &node_ids,
                    &group_ids,
                    field.clone(),
                ));
                if policy.mode != AppPolicyMode::Custom {
                    issues.push(ConfigIssue::blocking(
                        "app_policy_fallback_unexpected",
                        format!("{field}.route_after_rules"),
                        "仅自定义分流策略可设置规则后的回退出口",
                    ));
                }
            }
            let mut app_rule_ids = BTreeSet::new();
            issues.extend(validate_rules(
                &policy.rules,
                &format!("{field}.rules"),
                &mut app_rule_ids,
                self,
            ));
            if let Some(limit) = policy.upload_limit_kbps {
                if limit == 0 || limit > 10_000_000 {
                    issues.push(ConfigIssue::blocking(
                        "invalid_upload_limit",
                        format!("{field}.upload_limit_kbps"),
                        "上传限速需为 1..=10000000 KB/s",
                    ));
                }
            }
            if let Some(limit) = policy.download_limit_kbps {
                if limit == 0 || limit > 10_000_000 {
                    issues.push(ConfigIssue::blocking(
                        "invalid_download_limit",
                        format!("{field}.download_limit_kbps"),
                        "下载限速需为 1..=10000000 KB/s",
                    ));
                }
            }
            if let Some(limit) = policy.max_connections {
                if limit == 0 || limit > 1024 {
                    issues.push(ConfigIssue::blocking(
                        "invalid_max_connections",
                        format!("{field}.max_connections"),
                        "并发连接上限需为 1..=1024",
                    ));
                }
            }
            if let Some(quota) = policy.quota_bytes {
                if quota == 0 {
                    issues.push(ConfigIssue::blocking(
                        "invalid_quota",
                        format!("{field}.quota_bytes"),
                        "流量配额需大于 0",
                    ));
                }
            }
        }

        valid_ai_routing(&self.ai_routing, &node_ids, &group_ids, &mut issues);
        issues.extend(self.dns.validate());
        issues.extend(self.inbound.validate());
        issues.extend(self.capture.validate());
        issues.extend(self.coexistence.validate());
        if self.capture.mitm_enabled {
            // MITM is only usable with an explicit authorised host list.
            if self.capture.authorized_hosts.is_empty() {
                issues.push(ConfigIssue::blocking(
                    "mitm_no_authorized_hosts",
                    "capture.authorized_hosts",
                    "开启 HTTPS 调试前必须明确授权至少一个域名",
                ));
            }
        }

        if self.subscriptions.len() > MAX_SUBSCRIPTIONS {
            issues.push(ConfigIssue::blocking(
                "too_many_subscriptions",
                "subscriptions",
                format!("最多只能配置 {MAX_SUBSCRIPTIONS} 个订阅"),
            ));
        }
        let mut subscription_ids = BTreeSet::new();
        for (index, subscription) in self.subscriptions.iter().enumerate() {
            let field = format!("subscriptions[{index}]");
            if !valid_id(&subscription.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_subscription_id",
                    format!("{field}.id"),
                    "订阅 id 格式无效",
                ));
            }
            if !subscription_ids.insert(subscription.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_subscription_id",
                    format!("{field}.id"),
                    "订阅 id 重复",
                ));
            }
            if subscription.name.trim().is_empty()
                || subscription.name.chars().count() > MAX_NAME_LEN
            {
                issues.push(ConfigIssue::blocking(
                    "invalid_subscription_name",
                    format!("{field}.name"),
                    "订阅名称需为 1..=64 个字符",
                ));
            }
            if subscription.url_ref.trim().is_empty() {
                issues.push(ConfigIssue::blocking(
                    "subscription_url_missing",
                    format!("{field}.url_ref"),
                    "订阅缺少 URL 引用",
                ));
            }
        }
        for (index, issue) in self.import_issues.iter().enumerate() {
            if issue.is_blocking() {
                issues.push(ConfigIssue::blocking(
                    "import_blocking",
                    format!("import_issues[{index}]"),
                    format!("导入兼容性问题未解决：{}", issue.message),
                ));
            }
        }
        issues
    }

    pub fn blocking_issues(&self) -> Vec<ConfigIssue> {
        self.validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect()
    }
}

fn truncate_for_message(value: &str) -> String {
    let mut truncated: String = value.chars().take(64).collect();
    if value.chars().count() > 64 {
        truncated.push('…');
    }
    truncated
}

fn validate_rules(
    rules: &[Rule],
    field: &str,
    seen_ids: &mut BTreeSet<String>,
    profile: &Profile,
) -> Vec<ConfigIssue> {
    let mut issues = Vec::new();
    let node_ids: BTreeSet<String> = profile.nodes.iter().map(|n| n.id.clone()).collect();
    let group_ids: BTreeSet<String> = profile.groups.iter().map(|g| g.id.clone()).collect();
    for (index, rule) in rules.iter().enumerate() {
        let rule_field = format!("{field}[{index}]");
        if !valid_id(&rule.id) {
            issues.push(ConfigIssue::blocking(
                "invalid_rule_id",
                format!("{rule_field}.id"),
                "规则 id 格式无效",
            ));
        }
        if !seen_ids.insert(rule.id.clone()) {
            issues.push(ConfigIssue::blocking(
                "duplicate_rule_id",
                format!("{rule_field}.id"),
                "规则 id 重复",
            ));
        }
        let max_len = if rule.kind == RuleKind::ProcessPath {
            MAX_PROCESS_PATH_LEN
        } else {
            MAX_RULE_VALUE_LEN
        };
        if rule.value.trim().is_empty() || rule.value.chars().count() > max_len {
            issues.push(ConfigIssue::blocking(
                "invalid_rule_value",
                format!("{rule_field}.value"),
                format!("规则值需为 1..={max_len} 个字符"),
            ));
        } else if let Err(message) = normalize_rule_value(rule.kind, &rule.value) {
            issues.push(ConfigIssue::blocking(
                "invalid_rule_value",
                format!("{rule_field}.value"),
                message,
            ));
        }
        if rule.no_resolve && !matches!(rule.kind, RuleKind::IpCidr | RuleKind::RuleSet) {
            issues.push(ConfigIssue::warning(
                "rule_no_resolve_ignored",
                format!("{rule_field}.no_resolve"),
                "no-resolve 仅对 IP 类规则有意义，该规则会忽略此标记",
            ));
        }
        if rule.kind == RuleKind::RuleSet
            && !crate::builtin::is_builtin_rule_set(rule.value.trim())
            && !profile
                .rule_sets
                .iter()
                .any(|set| set.id == rule.value.trim())
        {
            issues.push(ConfigIssue::blocking(
                "rule_set_missing",
                format!("{rule_field}.value"),
                "规则引用的规则集不存在",
            ));
        }
        issues.extend(validate_target(
            &rule.target,
            &node_ids,
            &group_ids,
            rule_field,
        ));
    }
    issues
}

fn validate_target(
    target: &Target,
    node_ids: &BTreeSet<String>,
    group_ids: &BTreeSet<String>,
    field: String,
) -> Vec<ConfigIssue> {
    let mut issues = Vec::new();
    match target {
        Target::Outbound { id } => {
            if !valid_id(id) || !node_ids.contains(id) {
                issues.push(ConfigIssue::blocking(
                    "rule_target_missing",
                    format!("{field}.target"),
                    "规则引用的节点不存在",
                ));
            }
        }
        Target::Group { id } => {
            if !valid_id(id) || !group_ids.contains(id) {
                issues.push(ConfigIssue::blocking(
                    "rule_target_missing",
                    format!("{field}.target"),
                    "规则引用的策略组不存在",
                ));
            }
        }
        Target::Direct | Target::Reject => {}
    }
    issues
}

fn group_member_exists(profile: &Profile, member: &str) -> Option<()> {
    if member == "direct" || member == "reject" {
        return Some(());
    }
    if let Some(rest) = member.strip_prefix("node:") {
        return profile
            .nodes
            .iter()
            .any(|node| node.id == rest)
            .then_some(());
    }
    if let Some(rest) = member.strip_prefix("group:") {
        return profile
            .groups
            .iter()
            .any(|group| group.id == rest)
            .then_some(());
    }
    if profile.nodes.iter().any(|node| node.id == member) {
        return Some(());
    }
    if profile.groups.iter().any(|group| group.id == member) {
        return Some(());
    }
    None
}

fn group_has_no_cycle(profile: &Profile, group_id: &str, visiting: &mut BTreeSet<String>) -> bool {
    if !visiting.insert(group_id.to_owned()) {
        return false;
    }
    let Some(group) = profile.group(group_id) else {
        visiting.remove(group_id);
        return true;
    };
    for member in &group.members {
        let nested = member
            .strip_prefix("group:")
            .map(str::to_owned)
            .unwrap_or_else(|| member.clone());
        if profile.group(&nested).is_some() && !group_has_no_cycle(profile, &nested, visiting) {
            return false;
        }
    }
    visiting.remove(group_id);
    true
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID_LEN
        && id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | ':' | '.')
        })
}

fn valid_ai_routing(
    routing: &AiRoutingConfig,
    node_ids: &BTreeSet<String>,
    group_ids: &BTreeSet<String>,
    issues: &mut Vec<ConfigIssue>,
) {
    if routing.providers.len() > 128 {
        issues.push(ConfigIssue::blocking(
            "too_many_ai_providers",
            "ai_routing.providers",
            "AI 供应商网络路由最多 128 条",
        ));
    }
    let mut seen_hosts = BTreeSet::new();
    for (index, route) in routing.providers.iter().enumerate() {
        let field = format!("ai_routing.providers[{index}]");
        if route.provider_id.trim().is_empty() || route.provider_id.len() > 128 {
            issues.push(ConfigIssue::blocking(
                "invalid_ai_provider",
                format!("{field}.provider_id"),
                "AI 供应商 id 无效",
            ));
        }
        let host = route
            .host
            .trim()
            .trim_start_matches("*.")
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if host.is_empty()
            || host.len() > 253
            || host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '/')
            || host.parse::<IpAddr>().is_ok()
        {
            issues.push(ConfigIssue::blocking(
                "invalid_ai_host",
                format!("{field}.host"),
                "AI 供应商上游域名无效",
            ));
        } else if !seen_hosts.insert(host) {
            issues.push(ConfigIssue::blocking(
                "duplicate_ai_host",
                format!("{field}.host"),
                "同一 AI 供应商域名只能配置一条路由",
            ));
        }
        issues.extend(validate_target(&route.target, node_ids, group_ids, field));
    }
    if routing.agents.len() > 64 {
        issues.push(ConfigIssue::blocking(
            "too_many_ai_agents",
            "ai_routing.agents",
            "AI Agent 网络路由最多 64 条",
        ));
    }
    for (index, route) in routing.agents.iter().enumerate() {
        let field = format!("ai_routing.agents[{index}]");
        if route.agent_id.trim().is_empty() || route.agent_id.len() > 64 {
            issues.push(ConfigIssue::blocking(
                "invalid_ai_agent",
                format!("{field}.agent_id"),
                "AI Agent id 无效",
            ));
        }
        issues.extend(validate_target(&route.target, node_ids, group_ids, field));
    }
}

fn source_members(profile: &Profile, source: Option<&str>) -> Vec<String> {
    profile
        .nodes
        .iter()
        .filter(|n| n.subscription_id.as_deref() == source)
        .map(|n| n.id.clone())
        .collect()
}

/// A renamed or hand-edited group belongs to the user. Never rebuild it on refresh.
pub(crate) fn automatic_group<'a>(
    profile: &'a Profile,
    source: Option<&str>,
) -> Option<&'a ProxyGroup> {
    let name = match source {
        Some(id) => profile.subscription(id)?.name.as_str(),
        None => "自动选择",
    };
    let members = source_members(profile, source);
    profile.groups.iter().find(|group| {
        group.id.starts_with("auto_")
            && group.name == name
            && group.enabled
            && group.group_type == GroupType::UrlTest
            && group.members == members
    })
}

// A one-member group can still be an explicit routing destination.
fn group_has_bindings(profile: &Profile, id: &str) -> bool {
    let uses = |target: &Target| matches!(target,Target::Group{id: group} if group==id);
    let member = |value: &str| value.strip_prefix("group:").unwrap_or(value) == id;
    profile
        .groups
        .iter()
        .any(|g| g.members.iter().any(|m| member(m)))
        || profile.rules.iter().any(|r| uses(&r.target))
        || profile.app_policies.iter().any(|app| {
            app.target.as_ref().is_some_and(uses)
                || app.route_after_rules.as_ref().is_some_and(uses)
                || app.rules.iter().any(|rule| uses(&rule.target))
        })
        || profile.ai_routing.providers.iter().any(|r| uses(&r.target))
        || profile.ai_routing.agents.iter().any(|r| uses(&r.target))
        || profile
            .dns
            .servers
            .iter()
            .any(|server| server.via.as_deref().is_some_and(member))
}

pub(crate) fn sync_node_groups(
    previous: &Profile,
    profile: &mut Profile,
    subscription: Option<(&str, &str)>,
) {
    let source = subscription.map(|(id, _)| id);
    let members = source_members(profile, source);
    let name = subscription.map_or("自动选择", |(_, name)| name);
    let mut use_default = previous.nodes.is_empty()
        && previous.runtime.default_target == Target::Direct
        && !previous.runtime.imported_match;
    if let Some(group) = automatic_group(previous, source) {
        let Some(index) = profile.groups.iter().position(|g| g == group) else {
            return;
        };
        if members.len() >= 2 || (members.len() == 1 && group_has_bindings(profile, &group.id)) {
            profile.groups[index].members = members;
            profile.groups[index].name = name.to_owned();
            return;
        }
        profile.groups.remove(index);
        use_default =
            matches!(&profile.runtime.default_target,Target::Group{id} if id == &group.id);
    } else {
        let old = source_members(previous, source);
        if let [node] = old.as_slice() {
            use_default = !previous.runtime.imported_match
                && matches!(&previous.runtime.default_target, Target::Outbound{id} if id == node);
        } else if !old.is_empty() {
            return;
        }
        if source.is_none() && previous.groups.iter().any(|g| !g.id.starts_with("auto_")) {
            return;
        }
    }
    let target = create_source_target(profile, name, members);
    if use_default {
        profile.runtime.default_target = target;
    }
}

pub fn ensure_default_groups(profile: &mut Profile) {
    if profile.nodes.is_empty() || !profile.groups.is_empty() {
        return;
    }
    let members = profile.nodes.iter().map(|node| node.id.clone()).collect();
    profile.runtime.default_target = create_source_target(profile, "自动选择", members);
}

fn create_source_target(profile: &mut Profile, name: &str, members: Vec<String>) -> Target {
    match members.as_slice() {
        [] => return Target::Direct,
        [id] => return Target::Outbound { id: id.clone() },
        _ => {}
    }
    let id = crate::util::generate_id("auto");
    profile.groups.push(ProxyGroup {
        id: id.clone(),
        name: name.to_owned(),
        group_type: GroupType::UrlTest,
        members,
        selected: None,
        interval_seconds: 300,
        timeout_ms: 5000,
        tolerance_ms: 50,
        cooldown_seconds: 30,
        enabled: true,
    });
    Target::Group { id }
}

pub fn valid_identity_key(key: &str) -> bool {
    let Some((prefix, rest)) = key.split_once(':') else {
        return false;
    };
    if !matches!(prefix, "bundle" | "path" | "name" | "launch") {
        return false;
    }
    !rest.is_empty()
        && rest.len() <= 512
        && !rest.chars().any(char::is_control)
        && rest.trim() == rest
        && rest != ".."
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProtocol {
    /// Plain HTTP proxy tunnel (CONNECT).
    HttpConnect,
    /// HTTP CONNECT to a TLS-protected proxy endpoint.
    HttpsProxy,
    Socks5,
    Shadowsocks,
    Trojan,
    /// AnyTLS over TLS with multiplexed streams (TCP only).
    AnyTls,
}

impl ProxyProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HttpConnect => "http_connect",
            Self::HttpsProxy => "https_proxy",
            Self::Socks5 => "socks5",
            Self::Shadowsocks => "shadowsocks",
            Self::Trojan => "trojan",
            Self::AnyTls => "anytls",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "http_connect" | "http" => Some(Self::HttpConnect),
            "https_proxy" | "https" => Some(Self::HttpsProxy),
            "socks5" => Some(Self::Socks5),
            "shadowsocks" | "ss" => Some(Self::Shadowsocks),
            "trojan" => Some(Self::Trojan),
            "anytls" => Some(Self::AnyTls),
            _ => None,
        }
    }

    pub const fn requires_secret(self) -> bool {
        match self {
            Self::HttpConnect | Self::HttpsProxy | Self::Socks5 => false,
            Self::Shadowsocks | Self::Trojan | Self::AnyTls => true,
        }
    }

    pub const fn uses_tls(self) -> bool {
        matches!(self, Self::HttpsProxy | Self::Trojan | Self::AnyTls)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyNode {
    pub id: String,
    pub label: String,
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Opaque keychain reference; the credential itself never sits in JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_sni: Option<String>,
    /// Mirrors Clash's `skip-cert-verify: true` for this node only. Off unless
    /// the user explicitly imported a config that disabled verification.
    #[serde(default)]
    pub tls_insecure: bool,
    /// Non-secret fingerprint of the node credential used for subscription
    /// refresh matching. The credential itself stays in the secret store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_fingerprint: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_id: Option<String>,
    /// Non-secret origin description (`manual`, `clash`, `subscription:<id>`).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

fn default_enabled() -> bool {
    true
}

impl ProxyNode {
    /// Natural identity used to keep a stable node id across re-imports and
    /// subscription refreshes. Label and favourite state are intentionally not
    /// part of it.
    pub fn natural_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.protocol.as_str(),
            self.host.to_ascii_lowercase(),
            self.port,
            self.method.as_deref().unwrap_or(""),
            self.tls_sni.as_deref().unwrap_or(""),
            self.credential_fingerprint.as_deref().unwrap_or("")
        )
    }

    pub fn validate_basics(&self) -> Result<(), String> {
        if self.label.trim().is_empty() || self.label.chars().count() > MAX_NAME_LEN {
            return Err("节点名称需为 1..=64 个字符".to_owned());
        }
        if self.host.trim().is_empty()
            || self.host.len() > 253
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            || self.host.contains('/')
        {
            return Err("节点主机名无效".to_owned());
        }
        if self.port == 0 {
            return Err("节点端口需为 1..=65535".to_owned());
        }
        if self.protocol == ProxyProtocol::Shadowsocks
            && self.method.as_deref().unwrap_or("").trim().is_empty()
        {
            return Err("Shadowsocks 节点需要加密方法".to_owned());
        }
        if self.protocol.requires_secret()
            && self.secret_ref.as_deref().unwrap_or("").trim().is_empty()
        {
            return Err("节点缺少凭据引用".to_owned());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GroupType {
    Select,
    UrlTest,
    Fallback,
    LoadBalance,
}

impl GroupType {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Select => "手动选择",
            Self::UrlTest => "延迟优选",
            Self::Fallback => "故障转移",
            Self::LoadBalance => "负载均衡",
        }
    }
}

fn default_group_type() -> GroupType {
    GroupType::Select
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyGroup {
    pub id: String,
    pub name: String,
    #[serde(default = "default_group_type")]
    pub group_type: GroupType,
    #[serde(default)]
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
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Domain,
    DomainSuffix,
    DomainKeyword,
    IpCidr,
    Port,
    ProcessName,
    ProcessPath,
    RuleSet,
}

impl RuleKind {
    pub const fn wire_label(self) -> &'static str {
        match self {
            Self::Domain => "DOMAIN",
            Self::DomainSuffix => "DOMAIN-SUFFIX",
            Self::DomainKeyword => "DOMAIN-KEYWORD",
            Self::IpCidr => "IP-CIDR",
            Self::Port => "PORT",
            Self::ProcessName => "PROCESS-NAME",
            Self::ProcessPath => "PROCESS-PATH",
            Self::RuleSet => "RULE-SET",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "domain" => Some(Self::Domain),
            "domain_suffix" => Some(Self::DomainSuffix),
            "domain_keyword" => Some(Self::DomainKeyword),
            "ip_cidr" => Some(Self::IpCidr),
            "port" => Some(Self::Port),
            "process_name" => Some(Self::ProcessName),
            "process_path" => Some(Self::ProcessPath),
            "rule_set" => Some(Self::RuleSet),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    #[default]
    Direct,
    Reject,
    Outbound {
        id: String,
    },
    Group {
        id: String,
    },
}

impl Target {
    pub fn label(&self, profile: &Profile) -> String {
        match self {
            Self::Direct => "DIRECT".to_owned(),
            Self::Reject => "REJECT".to_owned(),
            Self::Outbound { id } => profile
                .node(id)
                .map(|node| node.label.clone())
                .unwrap_or_else(|| format!("缺失节点 {id}")),
            Self::Group { id } => profile
                .group(id)
                .map(|group| group.name.clone())
                .unwrap_or_else(|| format!("缺失策略组 {id}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub kind: RuleKind,
    pub value: String,
    pub target: Target,
    /// Clash `no-resolve`: an IP rule that must not trigger DNS resolution to
    /// match a hostname target. Without it, a domain connection whose first IP
    /// rule needs addresses resolves once and evaluates the IP rules.
    #[serde(default)]
    pub no_resolve: bool,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl Rule {
    pub fn normalized_value(&self) -> Result<String, String> {
        normalize_rule_value(self.kind, &self.value)
    }

    /// Human readable label using the rule's own canonical value.
    pub fn label(&self) -> String {
        let value = self
            .normalized_value()
            .unwrap_or_else(|_| self.value.trim().to_owned());
        format!("{} {}", self.kind.wire_label(), value)
    }
}

pub fn normalize_rule_value(kind: RuleKind, value: &str) -> Result<String, String> {
    match kind {
        RuleKind::Domain => normalize_domain(value, false),
        RuleKind::DomainSuffix => normalize_domain(value, true),
        RuleKind::DomainKeyword => {
            let keyword = value.trim().to_ascii_lowercase();
            if keyword.is_empty()
                || keyword.chars().count() > 128
                || keyword.chars().any(|c| {
                    c.is_whitespace()
                        || c.is_control()
                        || matches!(c, '/' | '\\' | '*' | '?' | '@' | ':' | '[' | ']')
                })
            {
                return Err("域名关键字无效".to_owned());
            }
            Ok(keyword)
        }
        RuleKind::IpCidr => {
            let trimmed = value.trim();
            let (host, prefix) = match trimmed.rsplit_once('/') {
                Some((host, prefix)) => (host, Some(prefix)),
                None => (trimmed, None),
            };
            let address: IpAddr = host.parse().map_err(|_| "IP 网段地址无效".to_owned())?;
            let max_prefix = match address {
                IpAddr::V4(_) => 32u8,
                IpAddr::V6(_) => 128u8,
            };
            let prefix = match prefix {
                Some(prefix) => prefix
                    .parse::<u8>()
                    .map_err(|_| "IP 网段前缀无效".to_owned())?,
                None => max_prefix,
            };
            if prefix > max_prefix {
                return Err("IP 网段前缀超出地址族范围".to_owned());
            }
            let network = match address {
                IpAddr::V4(v4) => {
                    let mask = if prefix == 0 {
                        0
                    } else {
                        u32::MAX << (32 - u32::from(prefix))
                    };
                    IpAddr::V4(std::net::Ipv4Addr::from(u32::from(v4) & mask))
                }
                IpAddr::V6(v6) => {
                    let mask = if prefix == 0 {
                        0
                    } else {
                        u128::MAX << (128 - u32::from(prefix))
                    };
                    IpAddr::V6(std::net::Ipv6Addr::from(u128::from(v6) & mask))
                }
            };
            Ok(format!("{network}/{prefix}"))
        }
        RuleKind::Port => normalize_port_spec(value),
        RuleKind::ProcessName => {
            let name = value.trim();
            if name.is_empty()
                || name.chars().count() > 255
                || name.chars().any(|c| c.is_control() || c == '/')
            {
                return Err("进程名称无效".to_owned());
            }
            Ok(name.to_owned())
        }
        RuleKind::ProcessPath => {
            let path = value.trim();
            if path.is_empty()
                || path.len() > MAX_PROCESS_PATH_LEN
                || !path.starts_with('/')
                || path.contains("..")
                || path.chars().any(|c| c.is_control() || c == '\0')
            {
                return Err("进程路径无效（需为绝对路径）".to_owned());
            }
            Ok(path.to_owned())
        }
        RuleKind::RuleSet => {
            let id = value.trim();
            if !valid_id(id) {
                return Err("规则集 id 无效".to_owned());
            }
            Ok(id.to_owned())
        }
    }
}

fn normalize_domain(value: &str, suffix: bool) -> Result<String, String> {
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
        || value.len() > 253
        || value.starts_with('.')
        || value.contains("..")
        || value.parse::<IpAddr>().is_ok()
        || value.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '/' | ':' | '*' | '@' | '?')
        })
        || !value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_')
        })
    {
        return Err("域名规则格式无效".to_owned());
    }
    Ok(value)
}

fn normalize_port_spec(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    let parse_port = |text: &str| -> Result<u16, String> {
        let port = text
            .parse::<u16>()
            .map_err(|_| "端口规则格式无效".to_owned())?;
        if port == 0 {
            return Err("端口需为 1..=65535".to_owned());
        }
        Ok(port)
    };
    if let Some((start, end)) = trimmed.split_once('-') {
        let start = parse_port(start)?;
        let end = parse_port(end)?;
        if start > end {
            return Err("端口范围起止顺序错误".to_owned());
        }
        return Ok(format!("{start}-{end}"));
    }
    Ok(parse_port(trimmed)?.to_string())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleSetKind {
    Domain,
    IpCidr,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuleSet {
    pub id: String,
    pub name: String,
    pub kind: RuleSetKind,
    #[serde(default)]
    pub entries: Vec<String>,
    /// Opaque display of where the data came from (`local-file`, `inline`).
    #[serde(default)]
    pub origin: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppPolicyMode {
    /// Inherit global rules.
    Default,
    /// Domestic direct, foreign via global proxy rules.
    Smart,
    Direct,
    Fixed,
    Custom,
    Block,
}

impl AppPolicyMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "默认策略",
            Self::Smart => "智能分流",
            Self::Direct => "始终直连",
            Self::Fixed => "指定出口",
            Self::Custom => "自定义分流",
            Self::Block => "禁止联网",
        }
    }
}

fn default_app_mode() -> AppPolicyMode {
    AppPolicyMode::Default
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuotaPeriod {
    Daily,
    Monthly,
}

impl QuotaPeriod {
    pub const fn seconds(self) -> u64 {
        match self {
            Self::Daily => 86_400,
            Self::Monthly => 30 * 86_400,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppPolicy {
    pub id: String,
    /// Stable identity key: `bundle:...`, `path:...`, `name:...`, `launch:...`.
    pub identity_key: String,
    pub label: String,
    #[serde(default = "default_app_mode")]
    pub mode: AppPolicyMode,
    /// Fixed exit (node or group) for `fixed`; optional for `custom` (default
    /// exit? no: only fixed uses this). Validated per mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// For `custom`: rules evaluated before falling back.
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// For `custom`: explicit fallback exit; `None` inherits global rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_after_rules: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_limit_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_limit_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_period: Option<QuotaPeriod>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DnsServerProtocol {
    Udp,
    Tcp,
    Doh,
    Dot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DnsRoute {
    System,
    Direct,
    Outbound { id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsServer {
    pub id: String,
    pub name: String,
    pub protocol: DnsServerProtocol,
    /// UDP/TCP: `host[:port]`; DoT: `host[:port]`; DoH: `https://...`.
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsSplitRule {
    pub suffix: String,
    pub server_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DnsLeakPolicy {
    FailClosed,
    AllowLocalFallback,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsConfig {
    #[serde(default = "default_dns_route")]
    pub default_route: DnsRoute,
    #[serde(default)]
    pub servers: Vec<DnsServer>,
    #[serde(default)]
    pub split: Vec<DnsSplitRule>,
    #[serde(default = "default_enabled")]
    pub cache: bool,
    #[serde(default = "default_cache_ttl")]
    pub cache_ttl_seconds: u32,
    #[serde(default = "default_enabled")]
    pub ipv4: bool,
    #[serde(default = "default_enabled")]
    pub ipv6: bool,
    #[serde(default = "default_leak_policy")]
    pub leak_policy: DnsLeakPolicy,
    /// Optional Fake-IP capability; off by default in M1.
    #[serde(default)]
    pub fake_ip: bool,
    /// Local host overrides (`hosts:`), normalized domain -> IP literals.
    /// Overrides take precedence over route/system DNS and are never sent to
    /// an upstream resolver.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hosts: std::collections::BTreeMap<String, Vec<String>>,
}

fn default_dns_route() -> DnsRoute {
    DnsRoute::System
}

fn default_cache_ttl() -> u32 {
    3600
}

fn default_leak_policy() -> DnsLeakPolicy {
    DnsLeakPolicy::FailClosed
}

fn is_self_virtual_dns(ip: IpAddr) -> bool {
    ip == IpAddr::V4(muxlayer_native_tun::config::TUN_IPV4_DNS)
        || ip == IpAddr::V6(muxlayer_native_tun::config::TUN_IPV6_DNS)
}

/// Extracts a literal IP host from a DNS server address without resolving
/// hostnames (validation must stay offline and deterministic).
fn dns_server_literal_ip(raw: &str, protocol: DnsServerProtocol) -> Option<IpAddr> {
    let raw = raw.trim();
    let authority = match protocol {
        DnsServerProtocol::Doh => {
            let rest = raw
                .strip_prefix("https://")
                .or_else(|| raw.strip_prefix("http://"))?;
            let authority = rest.split('/').next()?;
            authority.rsplit('@').next().unwrap_or(authority)
        }
        _ => raw,
    };
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        return rest[..end].parse::<IpAddr>().ok();
    }
    if let Ok(ip) = authority.parse::<IpAddr>() {
        return Some(ip);
    }
    if authority.matches(':').count() == 1 {
        return authority.split(':').next()?.parse::<IpAddr>().ok();
    }
    None
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            default_route: DnsRoute::System,
            servers: Vec::new(),
            split: Vec::new(),
            cache: true,
            cache_ttl_seconds: default_cache_ttl(),
            ipv4: true,
            ipv6: true,
            leak_policy: default_leak_policy(),
            fake_ip: false,
            hosts: std::collections::BTreeMap::new(),
        }
    }
}

impl DnsConfig {
    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        if self.hosts.len() > 4096 {
            issues.push(ConfigIssue::blocking(
                "dns_hosts_too_many",
                "dns.hosts",
                "DNS hosts 覆写条目超过上限 4096",
            ));
        }
        for (index, (domain, addresses)) in self.hosts.iter().enumerate() {
            let field = format!("dns.hosts[{index}]");
            let normalized = domain.trim().to_ascii_lowercase();
            if normalized.is_empty()
                || normalized.len() > 253
                || normalized
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace())
                || normalized.parse::<std::net::IpAddr>().is_ok()
            {
                issues.push(ConfigIssue::blocking(
                    "dns_hosts_invalid_domain",
                    &field,
                    format!("hosts 域名无效：{domain}"),
                ));
            }
            if addresses.is_empty() || addresses.len() > 32 {
                issues.push(ConfigIssue::blocking(
                    "dns_hosts_invalid_addresses",
                    &field,
                    format!("hosts 域名 {domain} 需要 1..=32 个 IP 地址"),
                ));
            }
            for address in addresses {
                if address.parse::<std::net::IpAddr>().is_err() {
                    issues.push(ConfigIssue::blocking(
                        "dns_hosts_invalid_ip",
                        &field,
                        format!("hosts 域名 {domain} 的地址不是 IP：{address}"),
                    ));
                }
            }
        }
        let mut server_ids = BTreeSet::new();
        for (index, server) in self.servers.iter().enumerate() {
            let field = format!("dns.servers[{index}]");
            if !valid_id(&server.id) {
                issues.push(ConfigIssue::blocking(
                    "invalid_dns_server_id",
                    format!("{field}.id"),
                    "DNS 服务器 id 格式无效",
                ));
            }
            if !server_ids.insert(server.id.clone()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_dns_server_id",
                    format!("{field}.id"),
                    "DNS 服务器 id 重复",
                ));
            }
            if server.name.trim().is_empty() || server.name.chars().count() > MAX_NAME_LEN {
                issues.push(ConfigIssue::blocking(
                    "invalid_dns_server_name",
                    format!("{field}.name"),
                    "DNS 服务器名称需为 1..=64 个字符",
                ));
            }
            let address = server.address.trim();
            if address.is_empty()
                || address.len() > 512
                || address.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                issues.push(ConfigIssue::blocking(
                    "invalid_dns_server_address",
                    format!("{field}.address"),
                    "DNS 服务器地址无效",
                ));
            } else {
                if let Some(ip) = dns_server_literal_ip(address, server.protocol) {
                    if is_self_virtual_dns(ip) {
                        issues.push(ConfigIssue::blocking(
                            "dns_server_self_loop",
                            format!("{field}.address"),
                            "DNS 服务器地址为 MuxLayer 虚拟解析器，会导致 DNS 递归",
                        ));
                    }
                }
                if server.protocol == DnsServerProtocol::Doh && !address.starts_with("https://") {
                    issues.push(ConfigIssue::blocking(
                        "doh_requires_https",
                        format!("{field}.address"),
                        "DoH 服务器必须使用 https:// 地址",
                    ));
                }
            }
            if let Some(via) = &server.via {
                if !valid_id(via) {
                    issues.push(ConfigIssue::blocking(
                        "invalid_dns_server_via",
                        format!("{field}.via"),
                        "DNS 出口 id 无效",
                    ));
                }
            }
        }
        if !self.ipv4 && !self.ipv6 {
            issues.push(ConfigIssue::blocking(
                "dns_no_address_family",
                "dns",
                "IPv4 与 IPv6 不能同时关闭",
            ));
        }
        if matches!(self.default_route, DnsRoute::Direct) && self.servers.is_empty() {
            issues.push(ConfigIssue::blocking(
                "dns_no_server",
                "dns",
                "DNS 默认路由为直连解析时必须配置至少一个 DNS 服务器",
            ));
        }
        if self.cache_ttl_seconds == 0 || self.cache_ttl_seconds > 86_400 {
            issues.push(ConfigIssue::blocking(
                "invalid_dns_cache_ttl",
                "dns.cache_ttl_seconds",
                "DNS 缓存时间需为 1..=86400 秒",
            ));
        }
        if self.split.len() > 256 {
            issues.push(ConfigIssue::blocking(
                "too_many_dns_split_rules",
                "dns.split",
                "DNS 分流规则过多",
            ));
        }
        let mut seen_suffixes = BTreeSet::new();
        for (index, rule) in self.split.iter().enumerate() {
            let field = format!("dns.split[{index}]");
            let suffix = rule
                .suffix
                .trim()
                .trim_start_matches('.')
                .trim_end_matches('.');
            if suffix.is_empty()
                || suffix.len() > 253
                || suffix.chars().any(|c| c.is_whitespace() || c.is_control())
                || suffix.contains('/')
                || suffix.contains('*')
            {
                issues.push(ConfigIssue::blocking(
                    "invalid_dns_split_suffix",
                    format!("{field}.suffix"),
                    "DNS 分流后缀无效",
                ));
            }
            if !seen_suffixes.insert(suffix.to_ascii_lowercase()) {
                issues.push(ConfigIssue::blocking(
                    "duplicate_dns_split_suffix",
                    format!("{field}.suffix"),
                    "DNS 分流后缀重复",
                ));
            }
            if !server_ids.contains(&rule.server_id) {
                issues.push(ConfigIssue::blocking(
                    "dns_split_server_missing",
                    format!("{field}.server_id"),
                    "DNS 分流引用的服务器不存在",
                ));
            }
        }
        issues
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InboundConfig {
    /// Preferred local proxy port. The desktop uses a temporary port only on conflict.
    #[serde(default = "default_mixed_port")]
    pub mixed_port: u16,
    /// LAN proxy is off by default and requires explicit authentication when
    /// enabled. External configuration import never turns this on.
    #[serde(default)]
    pub allow_lan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_auth_ref: Option<String>,
    /// User intent to take over the system proxy when connecting.
    #[serde(default)]
    pub system_proxy: bool,
    /// Whether this profile should be started when the network center opens.
    #[serde(default)]
    pub auto_connect: bool,
    /// Profiles predating this setting start only the loopback listener.
    /// An explicit false stays off. Only auto_connect restores takeover.
    #[serde(default = "default_enabled")]
    pub local_on_launch: bool,
    #[serde(default)]
    pub tun_enabled: bool,
    /// User intent to run the macOS transparent application proxy. Takes
    /// effect only while the local gateway runs and the signed system
    /// extension has been approved by the user.
    #[serde(default)]
    pub transparent_enabled: bool,
}

pub(crate) fn default_mixed_port() -> u16 {
    7890
}

impl Default for InboundConfig {
    fn default() -> Self {
        Self {
            mixed_port: default_mixed_port(),
            allow_lan: false,
            lan_auth_ref: None,
            system_proxy: false,
            auto_connect: false,
            local_on_launch: true,
            tun_enabled: false,
            transparent_enabled: false,
        }
    }
}

impl InboundConfig {
    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        if self.allow_lan && self.lan_auth_ref.as_deref().unwrap_or("").trim().is_empty() {
            issues.push(ConfigIssue::blocking(
                "lan_auth_required",
                "inbound.lan_auth_ref",
                "开启 LAN 代理必须配置访问认证",
            ));
        }
        issues
    }
}

pub const MAX_SELECTIVE_CAPTURE_PREFIXES: usize = 64;

/// How Native TUN coordinates with networks that already exist on the host.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CoexistenceStrategy {
    /// Preserve third-party specific routes and DNS; refuse only real
    /// conflicts (global/split-default takeover, overlapping ranges).
    #[default]
    Auto,
    /// Capture only the explicitly listed prefixes. Not exposed in the UI
    /// until it has passed real-host acceptance.
    Selective,
    /// MuxLayer owns the default internet path. Existing global takeovers
    /// and third-party traffic routes are reported instead of assumed safe.
    Exclusive,
}

impl CoexistenceStrategy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Selective => "selective",
            Self::Exclusive => "exclusive",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoexistencePolicy {
    #[serde(default)]
    pub strategy: CoexistenceStrategy,
    /// Canonical CIDR strings used by Selective Capture only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selective_capture: Vec<String>,
}

impl Default for CoexistencePolicy {
    fn default() -> Self {
        Self {
            strategy: CoexistenceStrategy::Auto,
            selective_capture: Vec::new(),
        }
    }
}

/// Parses one selective capture CIDR into its canonical network address,
/// prefix length and family. Rejects non-unicast scopes and /0.
pub fn parse_capture_cidr(raw: &str) -> Result<(IpAddr, u8), String> {
    let raw = raw.trim();
    let (address, prefix) = raw
        .split_once('/')
        .ok_or_else(|| "目标范围必须使用 CIDR，例如 203.0.113.0/24".to_owned())?;
    let address: IpAddr = address.parse().map_err(|_| "目标范围地址无效".to_owned())?;
    let prefix: u8 = prefix.parse().map_err(|_| "目标范围前缀无效".to_owned())?;
    let max = if address.is_ipv4() { 32 } else { 128 };
    if prefix == 0 || prefix > max {
        return Err(format!("目标范围前缀需为 1..={max}"));
    }
    if address.is_loopback() || address.is_multicast() || address.is_unspecified() {
        return Err("目标范围必须是非环回、非组播的单播网段".to_owned());
    }
    if let IpAddr::V6(v6) = address {
        if (v6.segments()[0] & 0xffc0) == 0xfe80 {
            return Err("不接受 link-local IPv6 目标范围".to_owned());
        }
    }
    let normalized = match address {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            let mask = u32::MAX << (32 - u32::from(prefix));
            IpAddr::V4(std::net::Ipv4Addr::from(bits & mask))
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            let mask = u128::MAX << (128 - u32::from(prefix));
            IpAddr::V6(std::net::Ipv6Addr::from(bits & mask))
        }
    };
    Ok((normalized, prefix))
}

impl CoexistencePolicy {
    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        if self.selective_capture.len() > MAX_SELECTIVE_CAPTURE_PREFIXES {
            issues.push(ConfigIssue::blocking(
                "too_many_capture_prefixes",
                "coexistence.selective_capture",
                format!("选择性接管最多支持 {MAX_SELECTIVE_CAPTURE_PREFIXES} 个目标范围"),
            ));
        }
        let mut seen = BTreeSet::new();
        for (index, raw) in self.selective_capture.iter().enumerate() {
            match parse_capture_cidr(raw) {
                Ok((address, prefix)) => {
                    if !seen.insert((address, prefix)) {
                        issues.push(ConfigIssue::blocking(
                            "duplicate_capture_prefix",
                            format!("coexistence.selective_capture[{index}]"),
                            "重复的选择性接管目标范围",
                        ));
                    }
                }
                Err(message) => issues.push(ConfigIssue::blocking(
                    "invalid_capture_prefix",
                    format!("coexistence.selective_capture[{index}]"),
                    message,
                )),
            }
        }
        if self.strategy == CoexistenceStrategy::Selective && self.selective_capture.is_empty() {
            issues.push(ConfigIssue::blocking(
                "selective_capture_empty",
                "coexistence.selective_capture",
                "选择性接管至少需要一个目标范围",
            ));
        }
        issues
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapturePolicy {
    #[serde(default)]
    pub mitm_enabled: bool,
    #[serde(default)]
    pub authorized_hosts: Vec<String>,
    #[serde(default)]
    pub excluded_hosts: Vec<String>,
    #[serde(default = "default_max_records")]
    pub max_records: u32,
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: u32,
}

fn default_max_records() -> u32 {
    512
}

fn default_max_body_bytes() -> u32 {
    65_536
}

impl Default for CapturePolicy {
    fn default() -> Self {
        Self {
            mitm_enabled: false,
            authorized_hosts: Vec::new(),
            excluded_hosts: Vec::new(),
            max_records: default_max_records(),
            max_body_bytes: default_max_body_bytes(),
        }
    }
}

impl CapturePolicy {
    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        if self.max_records == 0 || self.max_records > 4096 {
            issues.push(ConfigIssue::blocking(
                "invalid_capture_records",
                "capture.max_records",
                "抓包记录上限需为 1..=4096",
            ));
        }
        if self.max_body_bytes == 0 || self.max_body_bytes > 4 * 1024 * 1024 {
            issues.push(ConfigIssue::blocking(
                "invalid_capture_body_limit",
                "capture.max_body_bytes",
                "抓包正文上限需为 1..=4MiB",
            ));
        }
        for (index, host) in self.authorized_hosts.iter().enumerate() {
            if !valid_authorized_host(host) {
                issues.push(ConfigIssue::blocking(
                    "invalid_authorized_host",
                    format!("capture.authorized_hosts[{index}]"),
                    "授权域名必须是精确主机名（不支持通配符/前缀点）",
                ));
            }
        }
        issues
    }
}

pub fn valid_authorized_host(host: &str) -> bool {
    let host = host.trim();
    !host.is_empty()
        && host.len() <= 253
        && !host.contains('*')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && !host.chars().any(|c| c.is_whitespace() || c.is_control())
        && !host.contains('/')
        && !host.contains(':')
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeMode {
    #[default]
    Rule,
    Global,
    Direct,
}

impl RuntimeMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::Global => "global",
            Self::Direct => "direct",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeConfig {
    /// Missing in older profiles. Never relax their routing restrictions.
    #[serde(default)]
    pub fallback_direct: bool,
    #[serde(default = "default_enabled")]
    pub auto_select: bool,
    #[serde(default = "default_enabled")]
    pub smart_defaults: bool,
    /// An explicit MATCH/FINAL already handles all remaining destinations.
    #[serde(default)]
    pub imported_match: bool,
    #[serde(default)]
    pub mode: RuntimeMode,
    #[serde(default)]
    pub default_target: Target,
    #[serde(
        default = "default_probe_target",
        deserialize_with = "read_probe_target"
    )]
    pub probe_target: String,
    #[serde(default = "default_probe_interval")]
    pub probe_interval_seconds: u32,
}

fn default_probe_target() -> String {
    crate::probe::DEFAULT.into()
}

fn read_probe_target<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let raw = String::deserialize(d)?;
    Ok(if raw == "www.gstatic.com:80" {
        default_probe_target()
    } else {
        raw
    })
}

fn default_probe_interval() -> u32 {
    300
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            fallback_direct: false,
            auto_select: true,
            smart_defaults: true,
            imported_match: false,
            mode: RuntimeMode::Rule,
            default_target: Target::Direct,
            probe_target: default_probe_target(),
            probe_interval_seconds: default_probe_interval(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SubscriptionUsage {
    #[serde(default)]
    pub upload_bytes: u64,
    #[serde(default)]
    pub download_bytes: u64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_at: Option<i64>,
}

/// What an external source record fetches. A dynamic Outline access key is
/// still modelled as a source record (URL reference in the secret store) plus
/// its materialized node, never as a second rule engine.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionKind {
    #[default]
    Clash,
    OutlineDynamic,
}

impl SubscriptionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clash => "clash",
            Self::OutlineDynamic => "outline_dynamic",
        }
    }
}

fn default_subscription_kind() -> SubscriptionKind {
    SubscriptionKind::Clash
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Subscription {
    /// Last imported members by stable group ID. Local membership edits take ownership.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_members: BTreeMap<String, Vec<String>>,
    pub id: String,
    pub name: String,
    #[serde(default = "default_subscription_kind")]
    pub kind: SubscriptionKind,
    /// Keychain reference for the subscription URL. The URL (which usually
    /// contains a token) never lives in the profile JSON or logs.
    pub url_ref: String,
    /// Sanitized display source, e.g. `https://example.com`.
    #[serde(default)]
    pub source_label: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_refresh: bool,
    #[serde(default = "default_refresh_hours")]
    pub refresh_interval_hours: u32,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<SubscriptionUsage>,
    /// Nodes present in the last fetched subscription that the native engine
    /// cannot run (for example unsupported protocols). Shown separately from
    /// imported nodes; never fabricated when unknown.
    #[serde(default)]
    pub unsupported_nodes: usize,
}

fn default_refresh_hours() -> u32 {
    24
}

/// Snapshot of an external format converted into this native model, produced
/// by importers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportReport {
    pub source: String,
    pub issues: Vec<ConfigIssue>,
    pub converted_nodes: usize,
    pub converted_groups: usize,
    pub converted_rules: usize,
    pub unsupported_nodes: Vec<String>,
    pub unsupported_sections: Vec<String>,
}

impl ImportReport {
    pub fn has_blocking(&self) -> bool {
        self.issues.iter().any(ConfigIssue::is_blocking)
    }
}

/// Map from node id to its display index for deterministic diagnostics.
pub fn node_index(profile: &Profile) -> BTreeMap<String, usize> {
    profile
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.id.clone(), index))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_node(id: &str) -> ProxyNode {
        ProxyNode {
            id: id.to_owned(),
            label: "节点 A".to_owned(),
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".to_owned(),
            port: 1080,
            method: None,
            secret_ref: None,
            tls_sni: None,
            tls_insecure: false,
            credential_fingerprint: None,
            enabled: true,
            favorite: false,
            tags: Vec::new(),
            subscription_id: None,
            source: "manual".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn mixed_port_defaults_to_7890_and_respects_explicit_values() {
        assert_eq!(
            NativeConfig::default().active().unwrap().inbound.mixed_port,
            7890
        );
        let omitted: InboundConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.mixed_port, 7890);
        for port in [0, 8080] {
            let saved = serde_json::json!({ "mixed_port": port });
            let inbound: InboundConfig = serde_json::from_value(saved).unwrap();
            assert_eq!(inbound.mixed_port, port);
        }
    }

    #[test]
    fn default_config_is_valid() {
        let config = NativeConfig::default();
        let blocking: Vec<_> = config
            .validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect();
        assert!(blocking.is_empty(), "{blocking:?}");
        assert!(config.active().is_some());
    }

    #[test]
    fn rule_values_are_normalized_and_validated() {
        assert_eq!(
            normalize_rule_value(RuleKind::DomainSuffix, "  *.Example.COM. ").unwrap(),
            "example.com"
        );
        assert_eq!(
            normalize_rule_value(RuleKind::IpCidr, "10.0.0.1/8").unwrap(),
            "10.0.0.0/8"
        );
        assert_eq!(
            normalize_rule_value(RuleKind::IpCidr, "2001:db8::1/32").unwrap(),
            "2001:db8::/32"
        );
        assert_eq!(
            normalize_rule_value(RuleKind::Port, " 443 ").unwrap(),
            "443"
        );
        assert_eq!(
            normalize_rule_value(RuleKind::Port, "8000-8080").unwrap(),
            "8000-8080"
        );
        assert!(normalize_rule_value(RuleKind::Port, "9000-8000").is_err());
        assert!(normalize_rule_value(RuleKind::Domain, "1.2.3.4").is_err());
        assert!(normalize_rule_value(RuleKind::DomainSuffix, "*.bad domain").is_err());
        assert_eq!(
            normalize_rule_value(RuleKind::DomainKeyword, " AdS.Example ").unwrap(),
            "ads.example"
        );
    }

    #[test]
    fn references_must_exist_and_groups_cannot_cycle() {
        let mut profile = Profile::default();
        profile.nodes.push(sample_node("node_a"));
        profile.groups.push(ProxyGroup {
            id: "group_a".to_owned(),
            name: "A".to_owned(),
            group_type: GroupType::Select,
            members: vec!["node_a".to_owned(), "group_b".to_owned()],
            selected: None,
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
            enabled: true,
        });
        profile.groups.push(ProxyGroup {
            id: "group_b".to_owned(),
            name: "B".to_owned(),
            group_type: GroupType::Fallback,
            members: vec!["group_a".to_owned()],
            selected: None,
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
            enabled: true,
        });
        profile.rules.push(Rule {
            id: "rule_1".to_owned(),
            kind: RuleKind::DomainSuffix,
            value: "example.com".to_owned(),
            target: Target::Outbound {
                id: "missing".to_owned(),
            },
            no_resolve: false,
            enabled: true,
        });
        let codes: Vec<String> = profile
            .validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .map(|issue| issue.code)
            .collect();
        assert!(codes.contains(&"group_cycle".to_owned()));
        assert!(codes.contains(&"rule_target_missing".to_owned()));
        assert!(profile
            .resolve_target_nodes(&Target::Group {
                id: "group_a".to_owned()
            })
            .is_none());
    }

    #[test]
    fn importing_issues_block_activation() {
        let mut profile = Profile::default();
        profile.import_issues.push(ConfigIssue::blocking(
            "unsupported_rule",
            "rules[0]",
            "GEOIP 无数据",
        ));
        let blocking = profile.blocking_issues();
        assert_eq!(blocking.len(), 1);
        assert_eq!(blocking[0].code, "import_blocking");
    }

    #[test]
    fn app_policy_validation_requires_target_for_fixed() {
        let mut profile = Profile::default();
        profile.nodes.push(sample_node("node_a"));
        profile.app_policies.push(AppPolicy {
            id: "app_1".to_owned(),
            identity_key: "bundle:com.example.app".to_owned(),
            label: "示例".to_owned(),
            mode: AppPolicyMode::Fixed,
            target: None,
            rules: Vec::new(),
            route_after_rules: None,
            upload_limit_kbps: None,
            download_limit_kbps: None,
            max_connections: None,
            quota_bytes: None,
            quota_period: None,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        assert!(profile
            .validate()
            .iter()
            .any(|issue| issue.code == "app_policy_target_missing"));
    }

    #[test]
    fn identity_keys_and_authorized_hosts_are_strict() {
        assert!(valid_identity_key("bundle:com.example.app"));
        assert!(valid_identity_key("path:/usr/bin/curl"));
        assert!(!valid_identity_key("pid:123"));
        assert!(!valid_identity_key("bundle:"));
        assert!(valid_authorized_host("app.example.com"));
        assert!(!valid_authorized_host("*.example.com"));
        assert!(!valid_authorized_host(".example.com"));
    }

    #[test]
    fn coexistence_policy_validates_selective_capture_and_defaults_to_auto() {
        let policy = CoexistencePolicy::default();
        assert_eq!(policy.strategy, CoexistenceStrategy::Auto);
        assert!(policy.validate().is_empty());

        let mut policy = CoexistencePolicy {
            strategy: CoexistenceStrategy::Selective,
            selective_capture: Vec::new(),
        };
        assert!(policy
            .validate()
            .iter()
            .any(|issue| issue.code == "selective_capture_empty"));

        policy.selective_capture = vec!["203.0.113.255/24".to_owned(), "2001:db8::/32".to_owned()];
        assert!(policy.validate().is_empty(), "host bits are normalized");
        policy.selective_capture.push("203.0.113.1/24".to_owned());
        assert!(policy
            .validate()
            .iter()
            .any(|issue| issue.code == "duplicate_capture_prefix"));
        policy.selective_capture.push("0.0.0.0/0".to_owned());
        assert!(policy
            .validate()
            .iter()
            .any(|issue| issue.code == "invalid_capture_prefix"));
        assert_eq!(
            parse_capture_cidr("203.0.113.255/24").unwrap(),
            ("203.0.113.0".parse().unwrap(), 24)
        );
        assert!(parse_capture_cidr("127.0.0.0/8").is_err());
        assert!(parse_capture_cidr("fe80::/64").is_err());
    }
    #[test]
    fn dns_rejects_muxlayer_virtual_resolver_as_configured_upstream() {
        let mut config = DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![DnsServer {
                id: "self".to_owned(),
                name: "self".to_owned(),
                protocol: DnsServerProtocol::Udp,
                address: "172.19.0.2:53".to_owned(),
                via: None,
            }],
            ..DnsConfig::default()
        };
        assert!(config
            .validate()
            .iter()
            .any(|issue| issue.code == "dns_server_self_loop"));
        config.servers[0].protocol = DnsServerProtocol::Doh;
        config.servers[0].address = "https://[fdfe:dcba:9876::2]/dns-query".to_owned();
        assert!(config
            .validate()
            .iter()
            .any(|issue| issue.code == "dns_server_self_loop"));
        config.servers[0].address = "https://dns.example.com/dns-query".to_owned();
        assert!(!config
            .validate()
            .iter()
            .any(|issue| issue.code == "dns_server_self_loop"));
    }
}
