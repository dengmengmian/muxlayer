//! External configuration import (Clash YAML / proxy URI lists / base64
//! subscriptions).
//!
//! Import is a conversion, never a direct execution path: unsupported or
//! behaviour-changing fields are classified and reported, and anything that
//! would make routing differ silently is marked blocking. External configs
//! never enable MITM, system proxy, TUN, LAN exposure or scripts.

use std::fmt;

use base64::Engine as _;
use serde_json::{Map, Value};

use crate::config::{
    normalize_rule_value, ConfigIssue, DnsConfig, DnsRoute, DnsServer, DnsServerProtocol,
    DnsSplitRule, GroupType, ImportReport, IssueSeverity, Profile, ProxyGroup, ProxyNode,
    ProxyProtocol, Rule, RuleKind, RuleSet, RuleSetKind, RuntimeMode, Target, MAX_NODES, MAX_RULES,
    MAX_RULE_VALUE_LEN,
};
use crate::error::{NetworkError, NetworkResult};
use crate::util::{generate_id, node_secret_reference, now_ms, secret_fingerprint};

pub const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;
const MAX_YAML_DEPTH: usize = 32;
const MAX_YAML_NODES: usize = 120_000;

/// A secret produced by an import, waiting to be written to the secret store
/// only after the user confirms the import. `Debug` never prints the value.
pub struct PendingSecret {
    pub reference: String,
    pub value: String,
}

impl fmt::Debug for PendingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingSecret")
            .field("reference", &self.reference)
            .field("value", &"<redacted>")
            .finish()
    }
}

impl Drop for PendingSecret {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.value.zeroize();
    }
}

pub struct ImportedBundle {
    pub profile: Profile,
    pub pending_secrets: Vec<PendingSecret>,
    pub report: ImportReport,
}

impl fmt::Debug for ImportedBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportedBundle")
            .field("profile_id", &self.profile.id)
            .field("nodes", &self.profile.nodes.len())
            .field("report", &self.report)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub profile_id: Option<String>,
    pub profile_name: String,
    /// Existing nodes of the subscription being refreshed; matching natural
    /// keys keep their ids, favourites and app bindings.
    pub existing_nodes: Vec<ProxyNode>,
    /// Used for subscription imports so refreshed nodes keep their provenance.
    pub subscription_id: Option<String>,
    /// Subscription imports only consume `proxies`; rules, groups and other
    /// sections are ignored with a warning instead of blocking the plan.
    pub nodes_only: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            profile_id: None,
            profile_name: "导入配置".to_owned(),
            existing_nodes: Vec::new(),
            subscription_id: None,
            nodes_only: false,
        }
    }
}

#[derive(Debug, Default)]
struct ImportContext {
    issues: Vec<ConfigIssue>,
    pending_secrets: Vec<PendingSecret>,
    unsupported_nodes: Vec<String>,
    unsupported_sections: Vec<String>,
    existing_by_key: std::collections::BTreeMap<String, ProxyNode>,
    subscription_id: Option<String>,
}

impl ImportContext {
    fn new(options: &ImportOptions) -> Self {
        let existing_by_key = options
            .existing_nodes
            .iter()
            .map(|node| (node.natural_key(), node.clone()))
            .collect();
        Self {
            existing_by_key,
            subscription_id: options.subscription_id.clone(),
            ..Self::default()
        }
    }

    fn issue(
        &mut self,
        severity: IssueSeverity,
        code: &str,
        field: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.issues.push(ConfigIssue {
            severity,
            code: code.to_owned(),
            field: field.into(),
            message: message.into(),
            related_id: None,
        });
    }

    fn blocking(&mut self, code: &str, field: impl Into<String>, message: impl Into<String>) {
        self.issue(IssueSeverity::Blocking, code, field, message);
    }

    fn warning(&mut self, code: &str, field: impl Into<String>, message: impl Into<String>) {
        self.issue(IssueSeverity::Warning, code, field, message);
    }

    fn info(&mut self, code: &str, field: impl Into<String>, message: impl Into<String>) {
        self.issue(IssueSeverity::Info, code, field, message);
    }

    /// Reserve a node id + optional secret, reusing an existing id when the
    /// natural key matches (subscription refresh keeps identity stable).
    #[allow(clippy::too_many_arguments)]
    fn build_node(
        &mut self,
        _field_name: &str,
        protocol: ProxyProtocol,
        label: String,
        host: String,
        port: u16,
        method: Option<String>,
        tls_sni: Option<String>,
        tls_insecure: bool,
        secret_value: Option<String>,
        source: &str,
    ) -> ProxyNode {
        let fingerprint = secret_value
            .as_deref()
            .map(|value| secret_fingerprint(protocol.as_str(), value));
        let candidate = ProxyNode {
            id: String::new(),
            label: label.clone(),
            protocol,
            host: host.clone(),
            port,
            method: method.clone(),
            secret_ref: secret_value.as_ref().map(|_| String::new()),
            tls_sni: tls_sni.clone(),
            tls_insecure,
            credential_fingerprint: fingerprint.clone(),
            enabled: true,
            favorite: false,
            tags: Vec::new(),
            subscription_id: self.subscription_id.clone(),
            source: source.to_owned(),
            created_at_ms: now_ms(),
            updated_at_ms: now_ms(),
        };
        let natural_key = candidate.natural_key();
        if let Some(existing) = self.existing_by_key.get(&natural_key).cloned() {
            let mut node = existing;
            node.label = label;
            if self.subscription_id.is_some() {
                node.subscription_id = self.subscription_id.clone();
            }
            node.source = source.to_owned();
            node.tls_insecure = tls_insecure;
            node.updated_at_ms = now_ms();
            if let Some(value) = secret_value {
                // Rewrite the secret under the existing reference: a rotated
                // credential keeps the node id and its bindings.
                let reference = node
                    .secret_ref
                    .clone()
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| node_secret_reference(&node.id));
                self.pending_secrets.push(PendingSecret {
                    reference: reference.clone(),
                    value,
                });
                node.secret_ref = Some(reference);
            }
            node.credential_fingerprint = fingerprint;
            return node;
        }
        let id = generate_id("node");
        let reference = secret_value.as_ref().map(|value| {
            let reference = node_secret_reference(&id);
            self.pending_secrets.push(PendingSecret {
                reference: reference.clone(),
                value: value.clone(),
            });
            reference
        });
        let mut node = candidate;
        node.id = id;
        node.secret_ref = reference;
        node
    }
}

fn yaml_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn yaml_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    match map.get(key) {
        Some(Value::String(text)) => Some(text.as_str()),
        _ => None,
    }
}

fn yaml_string_any(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(yaml_string)
}

fn yaml_bool(map: &Map<String, Value>, key: &str) -> Option<bool> {
    match map.get(key) {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(Value::String(text)) => match text.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn yaml_u64(map: &Map<String, Value>, key: &str) -> Option<u64> {
    match map.get(key) {
        Some(Value::Number(number)) => number.as_u64(),
        Some(Value::String(text)) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn yaml_sequence<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Vec<Value>> {
    match map.get(key) {
        Some(Value::Array(items)) => Some(items),
        _ => None,
    }
}

/// Bounded structural walk before conversions: protects against pathological
/// nesting. Alias expansion is already bounded by the YAML parser.
fn check_yaml_limits(value: &Value) -> NetworkResult<()> {
    fn walk(value: &Value, depth: usize, count: &mut usize) -> NetworkResult<()> {
        if depth > MAX_YAML_DEPTH {
            return Err(NetworkError::invalid("YAML 嵌套层级过深"));
        }
        *count += 1;
        if *count > MAX_YAML_NODES {
            return Err(NetworkError::invalid("YAML 节点数量过多"));
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    walk(item, depth + 1, count)?;
                }
            }
            Value::Object(map) => {
                for item in map.values() {
                    walk(item, depth + 1, count)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut count = 0;
    walk(value, 0, &mut count)
}

const TOP_LEVEL_KNOWN: &[&str] = &[
    "proxies",
    "proxy-groups",
    "proxy-providers",
    "rules",
    "rule-providers",
    "dns",
    "mode",
    "ipv6",
    "allow-lan",
    "port",
    "socks-port",
    "mixed-port",
    "tun",
    "sniffer",
    "hosts",
    "script",
    "external-controller",
    "external-controller-tls",
    "external-controller-unix",
    "external-ui",
    "external-ui-url",
    "secret",
    "profile",
    "experimental",
    "interface-name",
    "routing-mark",
    "global-client-fingerprint",
    "find-process-mode",
    "unified-delay",
    "tcp-concurrent",
    "geodata-mode",
    "geox-url",
    "geo-auto-update",
    "keep-alive-interval",
    "log-level",
    "bind-address",
    "lan-allowed-ips",
    "tproxy-port",
    "redir-port",
    "authentication",
    "skip-auth-prefixes",
    "ntp",
    "etag-support",
    "unified-delay",
    "disable-keep-alive",
    "inbound-tfo",
];

/// Import a Clash YAML document into a native profile.
pub fn import_clash_yaml(yaml: &str, options: &ImportOptions) -> NetworkResult<ImportedBundle> {
    if yaml.len() > MAX_IMPORT_BYTES {
        return Err(NetworkError::invalid("配置内容过大（上限 2MiB）"));
    }
    if yaml.as_bytes().contains(&0) {
        return Err(NetworkError::invalid("配置包含非法控制字符"));
    }
    // Only mapping keys are read; duplicate keys would make behaviour
    // ambiguous, so reject them before conversion.
    let value: Value = serde_saphyr::from_str(yaml).map_err(|error| {
        NetworkError::with_detail("clash_parse_failed", "YAML 解析失败", error.to_string())
    })?;
    check_yaml_limits(&value)?;
    let Some(root) = value.as_object() else {
        return Err(NetworkError::invalid("配置根节点必须是 YAML 映射"));
    };

    let mut ctx = ImportContext::new(options);
    let mut profile = Profile {
        id: options
            .profile_id
            .clone()
            .unwrap_or_else(|| generate_id("profile")),
        name: if options.profile_name.trim().is_empty() {
            "导入配置".to_owned()
        } else {
            options.profile_name.trim().to_owned()
        },
        ..Profile::default()
    };
    let now = now_ms();
    profile.created_at_ms = now;
    profile.updated_at_ms = now;
    profile.import_issues.clear();

    // ── proxies ────────────────────────────────────────────────
    let mut name_to_node: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut unsupported_proxy_reasons: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut seen_proxy_names = std::collections::BTreeSet::new();
    if let Some(proxies) = root.get("proxies") {
        let Some(items) = proxies.as_array() else {
            ctx.blocking("proxies_not_list", "proxies", "proxies 必须是列表");
            return Ok(finish(profile, ctx, options));
        };
        for (index, item) in items.iter().enumerate() {
            let field = format!("proxies[{index}]");
            let Some(map) = item.as_object() else {
                ctx.blocking("proxy_not_map", &field, "代理条目不是映射");
                continue;
            };
            let Some(name) = yaml_string_any(map, "name").filter(|value| !value.trim().is_empty())
            else {
                ctx.blocking("proxy_name_missing", &field, "代理条目缺少 name");
                continue;
            };
            if !seen_proxy_names.insert(name.clone()) {
                ctx.blocking(
                    "duplicate_proxy_name",
                    &field,
                    format!("代理名称重复：{name}"),
                );
                continue;
            }
            match convert_proxy(map, &name, &mut ctx, &field) {
                Ok(ConvertedProxy::Node(node)) => {
                    name_to_node.insert(name.clone(), node.id.clone());
                    profile.nodes.push(node);
                    if profile.nodes.len() >= MAX_NODES {
                        ctx.blocking(
                            "too_many_nodes",
                            "proxies",
                            format!("节点数量超过上限 {MAX_NODES}，已停止导入其余节点"),
                        );
                        break;
                    }
                }
                Ok(ConvertedProxy::Unsupported(reason)) => {
                    unsupported_proxy_reasons.insert(name.clone(), reason);
                    ctx.unsupported_nodes.push(name);
                }
                Err(message) => {
                    ctx.blocking(
                        "invalid_proxy",
                        &field,
                        format!("代理 {name} 无效：{message}"),
                    );
                }
            }
        }
    }

    if options.nodes_only {
        // Subscription payloads are node sources first. Rules/groups inside
        // them belong to another tool's runtime and must not block importing
        // the nodes users actually need.
        let extra_sections: Vec<&str> =
            ["proxy-groups", "rules", "rule-providers", "proxy-providers"]
                .into_iter()
                .filter(|key| root.contains_key(*key))
                .collect();
        if !extra_sections.is_empty() {
            ctx.warning(
                "subscription_extra_sections_ignored",
                "subscriptions",
                format!(
                    "订阅中的 {} 不会导入，仅使用其中的节点",
                    extra_sections.join(" / ")
                ),
            );
        }
        profile.runtime.default_target = Target::Direct;
        return Ok(finish(profile, ctx, options));
    }

    // ── proxy-providers (recognised, never fetched/executed) ───
    let mut provider_names = std::collections::BTreeSet::new();
    if let Some(providers) = root.get("proxy-providers") {
        if let Some(map) = providers.as_object() {
            for (key, item) in map {
                provider_names.insert(key.clone());
                ctx.unsupported_sections
                    .push(format!("proxy-providers:{key}"));
                let _ = item;
            }
            if !provider_names.is_empty() {
                ctx.warning(
                    "proxy_provider_ignored",
                    "proxy-providers",
                    "已识别 proxy-providers，但 M1 不会自动拉取或执行外部提供者；其节点未导入",
                );
            }
        } else {
            ctx.warning(
                "proxy_provider_ignored",
                "proxy-providers",
                "proxy-providers 不是映射，已忽略",
            );
        }
    }

    // ── proxy-groups ───────────────────────────────────────────
    let mut group_name_to_id: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut unsupported_group_names = std::collections::BTreeSet::new();
    struct PendingGroup {
        name: String,
        id: String,
        group_type: GroupType,
        member_names: Vec<String>,
        interval_seconds: u32,
        timeout_ms: u32,
        tolerance_ms: u32,
        cooldown_seconds: u32,
        field: String,
    }
    let mut pending_groups: Vec<PendingGroup> = Vec::new();
    let mut seen_group_names = std::collections::BTreeSet::new();
    if let Some(groups) = root.get("proxy-groups") {
        let Some(items) = groups.as_array() else {
            ctx.blocking(
                "proxy_groups_not_list",
                "proxy-groups",
                "proxy-groups 必须是列表",
            );
            return Ok(finish(profile, ctx, options));
        };
        for (index, item) in items.iter().enumerate() {
            let field = format!("proxy-groups[{index}]");
            let Some(map) = item.as_object() else {
                ctx.blocking("group_not_map", &field, "策略组条目不是映射");
                continue;
            };
            let Some(name) = yaml_string_any(map, "name").filter(|value| !value.trim().is_empty())
            else {
                ctx.blocking("group_name_missing", &field, "策略组缺少 name");
                continue;
            };
            if !seen_group_names.insert(name.clone()) {
                ctx.blocking(
                    "duplicate_group_name",
                    &field,
                    format!("策略组名称重复：{name}"),
                );
                continue;
            }
            let kind = yaml_str(map, "type").unwrap_or("");
            let group_type = match kind.to_ascii_lowercase().as_str() {
                "select" => Some(GroupType::Select),
                "url-test" => Some(GroupType::UrlTest),
                "fallback" => Some(GroupType::Fallback),
                "load-balance" => Some(GroupType::LoadBalance),
                other => {
                    ctx.blocking(
                        "group_type_unsupported",
                        &field,
                        format!("策略组 {name} 类型 {other} 在 M1 不支持，无法生效"),
                    );
                    unsupported_group_names.insert(name.clone());
                    None
                }
            };
            let Some(group_type) = group_type else {
                continue;
            };
            let id = generate_id("group");
            group_name_to_id.insert(name.clone(), id.clone());
            let mut member_names: Vec<String> = Vec::new();
            if let Some(members) = yaml_sequence(map, "proxies") {
                for member in members {
                    if let Some(text) = yaml_string(member) {
                        member_names.push(text);
                    } else {
                        ctx.blocking(
                            "group_member_invalid",
                            &field,
                            format!("策略组 {name} 的成员条目无效"),
                        );
                    }
                }
            }
            if let Some(uses) = yaml_sequence(map, "use") {
                if !uses.is_empty() {
                    ctx.blocking(
                        "group_provider_unsupported",
                        &field,
                        format!("策略组 {name} 使用 proxy-provider（use），M1 不支持外部提供者"),
                    );
                }
            }
            for dynamic_key in [
                "filter",
                "exclude-filter",
                "exclude-type",
                "include-all",
                "include-all-proxies",
                "include-all-providers",
            ] {
                let present = match map.get(dynamic_key) {
                    Some(Value::Bool(true)) => true,
                    Some(Value::String(text)) if !text.trim().is_empty() => true,
                    Some(Value::Null) | None => false,
                    Some(Value::Bool(false)) => false,
                    Some(_) => true,
                };
                if present {
                    ctx.blocking(
                        "group_dynamic_filter_unsupported",
                        &field,
                        format!("策略组 {name} 的动态成员字段 {dynamic_key} 在 M1 不支持"),
                    );
                }
            }
            let interval_seconds = yaml_u64(map, "interval")
                .map(|value| value.clamp(1, 86_400) as u32)
                .unwrap_or(300);
            let timeout_ms = yaml_u64(map, "timeout")
                .map(|value| value.clamp(100, 60_000) as u32)
                .unwrap_or(4_000);
            let tolerance_ms = yaml_u64(map, "tolerance")
                .map(|value| value.min(60_000) as u32)
                .unwrap_or(50);
            pending_groups.push(PendingGroup {
                name,
                id,
                group_type,
                member_names,
                interval_seconds,
                timeout_ms,
                tolerance_ms,
                cooldown_seconds: 60,
                field,
            });
        }
    }
    for pending in pending_groups {
        let mut resolved: Vec<String> = Vec::new();
        let mut unresolved = false;
        for member in &pending.member_names {
            let target = match member.as_str() {
                "DIRECT" => Some("direct".to_owned()),
                "REJECT" | "REJECT-DROP" => Some("reject".to_owned()),
                name => {
                    if let Some(node_id) = name_to_node.get(name) {
                        Some(node_id.clone())
                    } else if let Some(group_id) = group_name_to_id.get(name) {
                        Some(group_id.clone())
                    } else if unsupported_proxy_reasons.contains_key(name) {
                        ctx.warning(
                            "group_member_skipped_unsupported",
                            &pending.field,
                            format!(
                                "策略组 {} 的成员 {} 使用了不支持的协议或传输（{}），已跳过该成员",
                                pending.name,
                                name,
                                unsupported_proxy_reasons
                                    .get(name)
                                    .map(String::as_str)
                                    .unwrap_or("unsupported")
                            ),
                        );
                        None
                    } else if unsupported_group_names.contains(name) {
                        ctx.blocking(
                            "group_member_unresolved",
                            &pending.field,
                            format!("策略组 {} 引用了不支持类型的策略组 {}", pending.name, name),
                        );
                        unresolved = true;
                        None
                    } else if provider_names.contains(name) {
                        ctx.blocking(
                            "provider_group_reference",
                            &pending.field,
                            format!("策略组 {} 引用了未导入的提供者 {}", pending.name, name),
                        );
                        unresolved = true;
                        None
                    } else {
                        ctx.blocking(
                            "group_member_unresolved",
                            &pending.field,
                            format!("策略组 {} 的成员 {} 不存在", pending.name, name),
                        );
                        unresolved = true;
                        None
                    }
                }
            };
            if let Some(target) = target {
                resolved.push(target);
            }
        }
        let selected = if pending.group_type == GroupType::Select {
            resolved.first().cloned()
        } else {
            None
        };
        let _ = unresolved;
        if resolved.is_empty() {
            if pending.member_names.is_empty() {
                ctx.blocking(
                    "group_empty",
                    &pending.field,
                    format!("策略组 {} 没有成员", pending.name),
                );
            } else {
                ctx.blocking(
                    "group_no_usable_members",
                    &pending.field,
                    format!("策略组 {} 没有可用成员", pending.name),
                );
            }
        } else if profile.groups.len() < 64 {
            profile.groups.push(ProxyGroup {
                id: pending.id,
                name: pending.name,
                group_type: pending.group_type,
                members: resolved,
                selected,
                interval_seconds: pending.interval_seconds,
                timeout_ms: pending.timeout_ms,
                tolerance_ms: pending.tolerance_ms,
                cooldown_seconds: pending.cooldown_seconds,
                enabled: true,
            });
        } else {
            ctx.blocking("too_many_groups", &pending.field, "策略组数量超过上限 64");
        }
    }

    // ── rule-providers ─────────────────────────────────────────
    let mut inline_sets: std::collections::BTreeMap<String, RuleSet> =
        std::collections::BTreeMap::new();
    let mut inline_classical: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut remote_rule_providers = std::collections::BTreeSet::new();
    if let Some(providers) = root.get("rule-providers") {
        if let Some(map) = providers.as_object() {
            for (key, item) in map {
                let name = key.clone();
                let Some(provider_map) = item.as_object() else {
                    remote_rule_providers.insert(name);
                    continue;
                };
                let behavior = yaml_str(provider_map, "behavior").unwrap_or("classical");
                let payload = yaml_sequence(provider_map, "payload");
                match payload {
                    Some(lines) => {
                        let entries: Vec<String> = lines
                            .iter()
                            .filter_map(yaml_string)
                            .map(|line| line.trim().to_owned())
                            .filter(|line| !line.is_empty() && !line.starts_with('#'))
                            .collect();
                        match behavior {
                            "domain" => {
                                let id = generate_id("rs");
                                inline_sets.insert(
                                    name.clone(),
                                    RuleSet {
                                        id,
                                        name: name.clone(),
                                        kind: RuleSetKind::Domain,
                                        entries,
                                        origin: "clash-rule-provider:inline".to_owned(),
                                    },
                                );
                            }
                            "ipcidr" => {
                                let id = generate_id("rs");
                                inline_sets.insert(
                                    name.clone(),
                                    RuleSet {
                                        id,
                                        name: name.clone(),
                                        kind: RuleSetKind::IpCidr,
                                        entries,
                                        origin: "clash-rule-provider:inline".to_owned(),
                                    },
                                );
                            }
                            "classical" => {
                                inline_classical.insert(name.clone(), entries);
                            }
                            other => {
                                ctx.blocking(
                                    "rule_provider_behavior_unsupported",
                                    "rule-providers",
                                    format!("规则提供者 {name} 的 behavior {other} 不支持"),
                                );
                                remote_rule_providers.insert(name);
                            }
                        }
                    }
                    None => {
                        remote_rule_providers.insert(name.clone());
                        ctx.unsupported_sections
                            .push(format!("rule-providers:{name}"));
                        ctx.warning(
                            "rule_provider_remote_unsupported",
                            "rule-providers",
                            format!(
                                "规则提供者 {name} 需要远程/文件内容，M1 不自动拉取；若被规则引用将无法生效"
                            ),
                        );
                    }
                }
            }
        }
    }

    // ── rules ──────────────────────────────────────────────────
    let mut default_target: Option<Target> = None;
    let mut default_set = false;
    if let Some(rules_value) = root.get("rules") {
        let Some(items) = rules_value.as_array() else {
            ctx.blocking("rules_not_list", "rules", "rules 必须是列表");
            return Ok(finish(profile, ctx, options));
        };
        for (index, item) in items.iter().enumerate() {
            let field = format!("rules[{index}]");
            let Some(text) = yaml_string(item) else {
                ctx.blocking("rule_invalid", &field, "规则条目不是字符串");
                continue;
            };
            if default_set {
                ctx.warning(
                    "rule_after_match",
                    &field,
                    "MATCH/FINAL 之后的规则不会生效，已忽略",
                );
                continue;
            }
            match convert_rule_line(
                &text,
                &name_to_node,
                &group_name_to_id,
                &unsupported_proxy_reasons,
                &unsupported_group_names,
                &provider_names,
                &inline_sets,
                &inline_classical,
                &mut ctx,
                &field,
                &mut profile.rule_sets,
            ) {
                RuleConversion::Rule(rule) => profile.rules.push(rule),
                RuleConversion::Default(target) => {
                    default_target = Some(target);
                    default_set = true;
                }
                RuleConversion::Expanded(rules) => {
                    for rule in rules {
                        if profile.rules.len() >= MAX_RULES {
                            ctx.blocking("too_many_rules", "rules", "规则数量超过上限");
                            break;
                        }
                        profile.rules.push(rule);
                    }
                }
                RuleConversion::Ignored => {}
            }
            if profile.rules.len() >= MAX_RULES {
                ctx.blocking(
                    "too_many_rules",
                    "rules",
                    format!("规则数量超过上限 {MAX_RULES}"),
                );
                break;
            }
        }
    }
    // A MATCH-only file also defines its own routing policy.
    profile.runtime.imported_match = default_set;
    profile.runtime.smart_defaults = !default_set && profile.rules.is_empty();
    if !default_set {
        ctx.warning(
            "default_match_missing",
            "rules",
            "未找到 MATCH/FINAL 规则；未匹配流量按 DIRECT 处理",
        );
        default_target = Some(Target::Direct);
    }
    profile.runtime.default_target = default_target.unwrap_or(Target::Direct);

    // ── mode / ports / security flags ──────────────────────────
    if let Some(mode) = yaml_str(root, "mode") {
        match mode.to_ascii_lowercase().as_str() {
            "rule" => profile.runtime.mode = RuntimeMode::Rule,
            "global" => profile.runtime.mode = RuntimeMode::Global,
            "direct" => profile.runtime.mode = RuntimeMode::Direct,
            other => ctx.blocking(
                "mode_unsupported",
                "mode",
                format!("mode {other} 不支持（支持 rule/global/direct）"),
            ),
        }
    }
    if let Some(ipv6) = yaml_bool(root, "ipv6") {
        profile.dns.ipv6 = ipv6;
    }
    if root.get("allow-lan").is_some() {
        if yaml_bool(root, "allow-lan").unwrap_or(false) {
            ctx.warning(
                "allow_lan_ignored",
                "allow-lan",
                "已忽略 allow-lan: true：外部配置不会自动开放 LAN 代理（原生默认关闭，需认证后手动开启）",
            );
        }
        ctx.info(
            "metadata_only",
            "allow-lan",
            "allow-lan 已转换：LAN 代理默认关闭，不随导入启用",
        );
    }
    let mixed = yaml_u64(root, "mixed-port").unwrap_or(0);
    let port = yaml_u64(root, "port").unwrap_or(0);
    let socks_port = yaml_u64(root, "socks-port").unwrap_or(0);
    if mixed > 0 {
        if mixed <= u16::MAX as u64 {
            profile.inbound.mixed_port = mixed as u16;
        } else {
            ctx.blocking("invalid_port", "mixed-port", "mixed-port 超出范围");
        }
        if (port > 0 && port != mixed) || (socks_port > 0 && socks_port != mixed) {
            ctx.warning(
                "port_behavior_difference",
                "port",
                "Clash 使用了不同的 port/socks-port；原生入口为单一 Mixed 端口（HTTP + SOCKS5），已按 mixed-port 生效",
            );
        }
    } else if port > 0 || socks_port > 0 {
        let chosen = if port > 0 { port } else { socks_port };
        if chosen <= u16::MAX as u64 {
            profile.inbound.mixed_port = chosen as u16;
        } else {
            ctx.blocking("invalid_port", "port", "端口超出范围");
        }
        if port > 0 && socks_port > 0 && port != socks_port {
            ctx.warning(
                "port_behavior_difference",
                "port",
                "Clash 的 HTTP 与 SOCKS 端口不同；原生入口为单一 Mixed 端口，已按 port 生效（SOCKS5 也在同一端口）",
            );
        } else {
            ctx.info("metadata_only", "port", "端口已转换为原生 Mixed 入口端口");
        }
    }
    if let Some(tun) = root.get("tun") {
        let enabled = tun
            .as_object()
            .and_then(|map| yaml_bool(map, "enable"))
            .unwrap_or(false);
        ctx.unsupported_sections.push("tun".to_owned());
        if enabled {
            ctx.warning(
                "tun_not_enabled",
                "tun",
                "Clash TUN 配置不会自动启用；MuxLayer 的 TUN 需用户单独授权与验证，当前保持关闭",
            );
        } else {
            ctx.info("metadata_only", "tun", "tun.enable=false，仅保留元数据");
        }
    }
    for security_key in [
        "external-controller",
        "external-controller-tls",
        "external-controller-unix",
    ] {
        if root.get(security_key).is_some() {
            ctx.warning(
                "external_controller_ignored",
                security_key,
                "已识别外部控制端口配置，M1 不会开放任何 Clash 兼容控制端口",
            );
        }
    }
    if root.get("secret").is_some() {
        ctx.warning(
            "secret_ignored",
            "secret",
            "已忽略 Clash API secret（不开放控制端口，不会写入日志）",
        );
    }
    if root.get("scripts").is_some() || root.get("script").is_some() {
        ctx.blocking(
            "script_unsupported",
            "script",
            "配置包含 Clash 脚本，M1 不会执行外部 Clash 脚本，无法保证行为一致",
        );
    }
    if let Some(hosts) = root.get("hosts") {
        if let Value::Object(map) = hosts {
            let mut converted = std::collections::BTreeMap::new();
            let mut alias_count = 0usize;
            let mut invalid_count = 0usize;
            for (domain, value) in map {
                let normalized = domain.trim().trim_end_matches('.').to_ascii_lowercase();
                if normalized.is_empty()
                    || normalized.len() > 253
                    || normalized.parse::<std::net::IpAddr>().is_ok()
                    || normalized
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace())
                {
                    invalid_count += 1;
                    continue;
                }
                let candidates: Vec<String> = match value {
                    Value::String(text) => vec![text.clone()],
                    Value::Array(items) => items.iter().filter_map(yaml_string).collect(),
                    _ => Vec::new(),
                };
                let mut addresses = Vec::new();
                let mut saw_alias = false;
                for candidate in candidates {
                    let candidate = candidate.trim().to_owned();
                    if candidate.parse::<std::net::IpAddr>().is_ok() {
                        addresses.push(candidate);
                    } else if !candidate.is_empty() {
                        saw_alias = true;
                    }
                }
                if !addresses.is_empty() {
                    addresses.truncate(32);
                    converted.insert(normalized, addresses);
                } else if saw_alias {
                    // Domain-to-domain aliases change which name is resolved
                    // upstream and cannot be represented as local IP answers.
                    alias_count += 1;
                } else {
                    invalid_count += 1;
                }
            }
            if !converted.is_empty() {
                profile.dns.hosts = converted;
            }
            if alias_count > 0 {
                ctx.warning(
                    "hosts_alias_unsupported",
                    "hosts",
                    format!(
                        "hosts 中有 {alias_count} 条域名→域名别名映射未转换（仅 IP 覆写生效），解析走向可能与 Clash 不同"
                    ),
                );
            }
            if invalid_count > 0 {
                ctx.warning(
                    "hosts_invalid_ignored",
                    "hosts",
                    format!("hosts 中有 {invalid_count} 条无效条目已忽略（仅支持域名→IP）"),
                );
            }
        } else if !matches!(hosts, Value::Null) {
            ctx.warning("hosts_invalid_ignored", "hosts", "hosts 不是映射，已忽略");
        }
    }
    if root.get("sniffer").is_some() {
        ctx.warning(
            "sniffer_ignored",
            "sniffer",
            "已识别 sniffer 配置；M1 不启用协议嗅探（行为差异已记录）",
        );
    }
    if let Some(dns) = root.get("dns") {
        convert_dns(dns, &mut profile.dns, &mut ctx);
    }
    for (key, _) in root {
        let key = key.clone();
        if !TOP_LEVEL_KNOWN.contains(&key.as_str()) {
            ctx.warning(
                "unknown_section",
                key.clone(),
                format!("未识别的顶层字段 {key} 已保留为元数据，未生效"),
            );
        } else if matches!(
            key.as_str(),
            "profile"
                | "experimental"
                | "interface-name"
                | "routing-mark"
                | "global-client-fingerprint"
                | "find-process-mode"
                | "unified-delay"
                | "tcp-concurrent"
                | "geodata-mode"
                | "geox-url"
                | "geo-auto-update"
                | "keep-alive-interval"
                | "log-level"
                | "bind-address"
                | "lan-allowed-ips"
                | "tproxy-port"
                | "redir-port"
                | "authentication"
                | "skip-auth-prefixes"
                | "ntp"
                | "etag-support"
                | "disable-keep-alive"
                | "inbound-tfo"
                | "external-ui"
                | "external-ui-url"
        ) {
            ctx.info(
                "metadata_only",
                key.clone(),
                format!("字段 {key} 仅保留元数据"),
            );
        }
    }

    // A few cross-checks: blocking rule-provider references were already added
    // during rule conversion. Guard against accidental protocol activation.
    profile.capture.mitm_enabled = false;
    profile.inbound.allow_lan = false;
    profile.inbound.system_proxy = false;
    profile.inbound.tun_enabled = false;
    profile.import_issues.clear();
    profile.import_issues.extend(ctx.issues.iter().cloned());
    Ok(finish_with_secrets(profile, ctx, options))
}

fn finish(profile: Profile, ctx: ImportContext, options: &ImportOptions) -> ImportedBundle {
    finish_with_secrets(profile, ctx, options)
}

fn finish_with_secrets(
    mut profile: Profile,
    ctx: ImportContext,
    _options: &ImportOptions,
) -> ImportedBundle {
    let issues = ctx.issues.clone();
    let converted_nodes = profile.nodes.len();
    let converted_groups = profile.groups.len();
    let converted_rules = profile.rules.len();
    profile.import_issues = issues.clone();
    ImportReport {
        source: "clash".to_owned(),
        issues,
        converted_nodes,
        converted_groups,
        converted_rules,
        unsupported_nodes: ctx.unsupported_nodes,
        unsupported_sections: ctx.unsupported_sections,
    }
    .into_bundle(profile, ctx.pending_secrets)
}

trait ReportExt {
    fn into_bundle(self, profile: Profile, secrets: Vec<PendingSecret>) -> ImportedBundle;
}

impl ReportExt for ImportReport {
    fn into_bundle(self, profile: Profile, pending_secrets: Vec<PendingSecret>) -> ImportedBundle {
        ImportedBundle {
            profile,
            pending_secrets,
            report: self,
        }
    }
}

#[allow(clippy::large_enum_variant)]
enum ConvertedProxy {
    Node(ProxyNode),
    Unsupported(String),
}

fn convert_proxy(
    map: &Map<String, Value>,
    name: &str,
    ctx: &mut ImportContext,
    field: &str,
) -> Result<ConvertedProxy, String> {
    let kind = yaml_str(map, "type")
        .ok_or_else(|| "缺少 type".to_owned())?
        .to_ascii_lowercase();
    let supported = matches!(
        kind.as_str(),
        "http" | "https" | "socks5" | "ss" | "trojan" | "anytls"
    );
    if !supported {
        let reason = format!("协议 {kind} 在 M1 不支持");
        ctx.issue(
            IssueSeverity::Warning,
            "proxy_unsupported_protocol",
            format!("{field}.type"),
            format!("节点 {name}：{reason}，未导入"),
        );
        return Ok(ConvertedProxy::Unsupported(reason));
    }
    let host = yaml_string_any(map, "server")
        .or_else(|| yaml_string_any(map, "host"))
        .ok_or_else(|| "缺少 server".to_owned())?;
    let port = yaml_u64(map, "port")
        .or_else(|| yaml_u64(map, "server_port"))
        .ok_or_else(|| "缺少 port".to_owned())?;
    if port == 0 || port > u16::MAX as u64 {
        return Err("端口超出范围".to_owned());
    }
    let port = port as u16;

    let skip_cert = yaml_bool(map, "skip-cert-verify").unwrap_or(false);
    if skip_cert {
        ctx.warning(
            "tls_verification_disabled",
            format!("{field}.skip-cert-verify"),
            format!("节点 {name} 设置了 skip-cert-verify: true：该节点出站不校验上游 TLS 证书（与 Clash 行为一致，存在中间人风险）"),
        );
    }
    let username = yaml_string_any(map, "username");
    let password = yaml_string_any(map, "password");
    let sni = yaml_string_any(map, "sni")
        .or_else(|| yaml_string_any(map, "servername"))
        .or_else(|| {
            yaml_str(map, "type").map(|kind| {
                if kind.eq_ignore_ascii_case("https")
                    || kind.eq_ignore_ascii_case("trojan")
                    || kind.eq_ignore_ascii_case("anytls")
                {
                    host.clone()
                } else {
                    String::new()
                }
            })
        })
        .filter(|value| !value.trim().is_empty());
    let tls_insecure = skip_cert;

    let mut node = match kind.as_str() {
        "http" => {
            let secret = match (username.clone(), password.clone()) {
                (Some(user), Some(pass)) => Some(format!("{user}:{pass}")),
                (Some(user), None) => Some(format!("{user}:")),
                (None, Some(pass)) => Some(format!(":{pass}")),
                (None, None) => None,
            };
            ctx.info(
                "proxy_behavior_difference",
                format!("{field}.type"),
                format!("节点 {name}：Clash http 映射为 HTTP CONNECT 隧道（不支持 absolute-form 明文转发）"),
            );
            ctx.build_node(
                field,
                ProxyProtocol::HttpConnect,
                name.to_owned(),
                host,
                port,
                None,
                None,
                false,
                secret,
                "clash",
            )
        }
        "https" => {
            let secret = match (username.clone(), password.clone()) {
                (Some(user), Some(pass)) => Some(format!("{user}:{pass}")),
                (Some(user), None) => Some(format!("{user}:")),
                (None, Some(pass)) => Some(format!(":{pass}")),
                (None, None) => None,
            };
            ctx.build_node(
                field,
                ProxyProtocol::HttpsProxy,
                name.to_owned(),
                host,
                port,
                None,
                sni,
                tls_insecure,
                secret,
                "clash",
            )
        }
        "socks5" => {
            if yaml_bool(map, "tls").unwrap_or(false) {
                ctx.blocking(
                    "unsupported_transport",
                    format!("{field}.tls"),
                    format!("节点 {name} 使用 SOCKS5 over TLS，M1 不支持"),
                );
            }
            let secret = match (username.clone(), password.clone()) {
                (Some(user), Some(pass)) => Some(format!("{user}:{pass}")),
                (Some(user), None) => Some(format!("{user}:")),
                (None, Some(pass)) => Some(format!(":{pass}")),
                (None, None) => None,
            };
            ctx.build_node(
                field,
                ProxyProtocol::Socks5,
                name.to_owned(),
                host,
                port,
                None,
                None,
                false,
                secret,
                "clash",
            )
        }
        "ss" => {
            let method = yaml_string_any(map, "cipher").ok_or_else(|| "缺少 cipher".to_owned())?;
            let pass = password.clone().ok_or_else(|| "缺少 password".to_owned())?;
            let mut unsupported_reason: Option<String> = None;
            if !crate::outline::SUPPORTED_CIPHERS.contains(&method.as_str()) {
                ctx.warning(
                    "proxy_unsupported_cipher",
                    format!("{field}.cipher"),
                    format!("节点 {name} 的 Shadowsocks 加密方法 {method} 不受支持，已跳过该节点"),
                );
                unsupported_reason = Some(format!("Shadowsocks 加密方法 {method} 不支持"));
            }
            let mut unsupported_transports = Vec::new();
            for transport_key in ["plugin", "plugin-opts", "udp-over-tcp"] {
                let present = match map.get(transport_key) {
                    Some(Value::String(text)) => !text.trim().is_empty(),
                    Some(Value::Bool(true)) => true,
                    Some(Value::Object(m)) => !m.is_empty(),
                    _ => false,
                };
                if present {
                    unsupported_transports.push(transport_key);
                }
            }
            if !unsupported_transports.is_empty() {
                ctx.warning(
                    "proxy_unsupported_transport",
                    field,
                    format!(
                        "节点 {name} 使用 Shadowsocks {}，已跳过该节点",
                        unsupported_transports.join("/")
                    ),
                );
                unsupported_reason.get_or_insert_with(|| {
                    format!("Shadowsocks {} 不支持", unsupported_transports.join("/"))
                });
            }
            if let Some(reason) = unsupported_reason {
                return Ok(ConvertedProxy::Unsupported(reason));
            }
            ctx.build_node(
                field,
                ProxyProtocol::Shadowsocks,
                name.to_owned(),
                host,
                port,
                Some(method),
                None,
                false,
                Some(pass),
                "clash",
            )
        }
        "trojan" => {
            let pass = password.clone().ok_or_else(|| "缺少 password".to_owned())?;
            for transport_key in [
                "network",
                "ws-opts",
                "grpc-opts",
                "reality-opts",
                "flow",
                "plugin",
            ] {
                let present = match map.get(transport_key) {
                    Some(Value::String(text)) => {
                        !text.trim().is_empty()
                            && (transport_key != "network" || !text.eq_ignore_ascii_case("tcp"))
                    }
                    Some(Value::Object(m)) => !m.is_empty(),
                    Some(Value::Bool(true)) => true,
                    _ => false,
                };
                if present {
                    ctx.blocking(
                        "unsupported_transport",
                        format!("{field}.{transport_key}"),
                        format!("节点 {name} 的 Trojan {transport_key} 传输选项在 M1 不支持"),
                    );
                }
            }
            if yaml_bool(map, "udp").unwrap_or(false) {
                ctx.warning(
                    "proxy_behavior_difference",
                    format!("{field}.udp"),
                    format!("节点 {name}：Trojan UDP 转发在 M1 不支持（UDP 连接会明确失败）"),
                );
            }
            ctx.build_node(
                field,
                ProxyProtocol::Trojan,
                name.to_owned(),
                host,
                port,
                None,
                sni,
                tls_insecure,
                Some(pass),
                "clash",
            )
        }
        "anytls" => {
            let pass = password.clone().ok_or_else(|| "缺少 password".to_owned())?;
            for transport_key in [
                "network",
                "ws-opts",
                "grpc-opts",
                "reality-opts",
                "flow",
                "plugin",
            ] {
                let present = match map.get(transport_key) {
                    Some(Value::String(text)) => {
                        !text.trim().is_empty()
                            && (transport_key != "network" || !text.eq_ignore_ascii_case("tcp"))
                    }
                    Some(Value::Object(m)) => !m.is_empty(),
                    Some(Value::Bool(true)) => true,
                    _ => false,
                };
                if present {
                    ctx.blocking(
                        "unsupported_transport",
                        format!("{field}.{transport_key}"),
                        format!("节点 {name} 的 AnyTLS {transport_key} 传输选项在 M1 不支持"),
                    );
                }
            }
            if yaml_bool(map, "udp").unwrap_or(false) {
                ctx.warning(
                    "proxy_behavior_difference",
                    format!("{field}.udp"),
                    format!("节点 {name}：AnyTLS UDP 转发在 M1 不支持（UDP 连接会明确失败）"),
                );
            }
            if map.get("client-fingerprint").is_some() {
                ctx.info(
                    "proxy_behavior_difference",
                    format!("{field}.client-fingerprint"),
                    format!("节点 {name}：client-fingerprint 的 TLS 指纹模拟未复刻（使用标准 TLS 握手）"),
                );
            }
            if map.get("alpn").is_some() {
                ctx.info(
                    "metadata_only",
                    format!("{field}.alpn"),
                    format!("节点 {name} 的 alpn 列表已记录；原生 AnyTLS 客户端使用默认 TLS ALPN"),
                );
            }
            ctx.build_node(
                field,
                ProxyProtocol::AnyTls,
                name.to_owned(),
                host,
                port,
                None,
                sni,
                tls_insecure,
                Some(pass),
                "clash",
            )
        }
        _ => unreachable!("supported kinds handled above"),
    };
    // Unknown per-node fields: report, and block on ones that change routing.
    const NODE_KNOWN_COMMON: &[&str] = &[
        "name",
        "type",
        "server",
        "host",
        "port",
        "server_port",
        "username",
        "password",
        "cipher",
        "sni",
        "servername",
        "skip-cert-verify",
        "udp",
        "tls",
        "plugin",
        "plugin-opts",
        "udp-over-tcp",
        "network",
        "ws-opts",
        "grpc-opts",
        "reality-opts",
        "flow",
        "tfo",
        "mptcp",
        "ip-version",
        "client-fingerprint",
        "alpn",
        "fingerprint",
        "h2-opts",
        "http-opts",
        "packet-encoding",
        "smux",
        "brutal-opts",
        "obfs",
        "obfs-password",
        "up",
        "down",
        "ports",
        "hop-interval",
        "congestion-controller",
        "udp-relay-mode",
        "reduce-rtt",
        "heartbeat-interval",
    ];
    for (key, _) in map {
        let key = key.clone();
        if !NODE_KNOWN_COMMON.contains(&key.as_str()) {
            if key == "dialer-proxy" {
                ctx.blocking(
                    "unsupported_transport",
                    format!("{field}.{key}"),
                    format!("节点 {name} 使用 dialer-proxy（链式代理），M1 不支持"),
                );
            } else {
                ctx.warning(
                    "unknown_field",
                    format!("{field}.{key}"),
                    format!("节点 {name} 的字段 {key} 未识别，已忽略（仅保留元数据）"),
                );
            }
        }
    }
    node.label = name.to_owned();
    Ok(ConvertedProxy::Node(node))
}

enum RuleConversion {
    Rule(Rule),
    Default(Target),
    Expanded(Vec<Rule>),
    Ignored,
}

#[allow(clippy::too_many_arguments)]
fn convert_rule_line(
    line: &str,
    name_to_node: &std::collections::BTreeMap<String, String>,
    group_name_to_id: &std::collections::BTreeMap<String, String>,
    unsupported_proxy_reasons: &std::collections::BTreeMap<String, String>,
    unsupported_group_names: &std::collections::BTreeSet<String>,
    provider_names: &std::collections::BTreeSet<String>,
    inline_sets: &std::collections::BTreeMap<String, RuleSet>,
    inline_classical: &std::collections::BTreeMap<String, Vec<String>>,
    ctx: &mut ImportContext,
    field: &str,
    rule_sets: &mut Vec<RuleSet>,
) -> RuleConversion {
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    if parts.is_empty() || parts[0].is_empty() {
        return RuleConversion::Ignored;
    }
    let kind_token = parts[0].to_ascii_uppercase();
    if matches!(kind_token.as_str(), "MATCH" | "FINAL") {
        if parts.len() < 2 {
            ctx.blocking("invalid_rule", field, format!("{kind_token} 规则缺少目标"));
            return RuleConversion::Ignored;
        }
        let target = resolve_rule_target(
            parts[1],
            name_to_node,
            group_name_to_id,
            unsupported_proxy_reasons,
            unsupported_group_names,
            provider_names,
            ctx,
            field,
        );
        return match target {
            Some(target) => RuleConversion::Default(target),
            None => RuleConversion::Ignored,
        };
    }
    if parts.len() < 3 {
        ctx.blocking(
            "invalid_rule",
            field,
            format!("规则格式无效：{}", truncate(line)),
        );
        return RuleConversion::Ignored;
    }
    let value = parts[1];
    let target_text = parts[2];
    if kind_token == "RULE-SET" {
        let mut no_resolve = false;
        for param in &parts[3..] {
            if param.is_empty() {
                continue;
            }
            if param.eq_ignore_ascii_case("no-resolve") {
                no_resolve = true;
            } else {
                ctx.blocking(
                    "rule_param_unsupported",
                    field,
                    format!("规则参数 {param} 在 M1 不支持"),
                );
                return RuleConversion::Ignored;
            }
        }
        let target = match resolve_rule_target(
            target_text,
            name_to_node,
            group_name_to_id,
            unsupported_proxy_reasons,
            unsupported_group_names,
            provider_names,
            ctx,
            field,
        ) {
            Some(target) => target,
            None => return RuleConversion::Ignored,
        };
        if let Some(set) = inline_sets.get(value) {
            let existing = rule_sets.iter().find(|item| item.id == set.id).cloned();
            if existing.is_none() {
                rule_sets.push(set.clone());
            }
            return RuleConversion::Rule(Rule {
                id: generate_id("rule"),
                kind: RuleKind::RuleSet,
                value: set.id.clone(),
                target,
                no_resolve,
                enabled: true,
            });
        }
        if let Some(classical) = inline_classical.get(value) {
            let mut expanded = Vec::new();
            for entry in classical {
                let sub_parts: Vec<&str> = entry.split(',').map(str::trim).collect();
                if sub_parts.len() < 2 {
                    continue;
                }
                let sub_kind = match sub_parts[0].to_ascii_uppercase().as_str() {
                    "DOMAIN" => RuleKind::Domain,
                    "DOMAIN-SUFFIX" => RuleKind::DomainSuffix,
                    "DOMAIN-KEYWORD" => RuleKind::DomainKeyword,
                    "IP-CIDR" | "IP-CIDR6" => RuleKind::IpCidr,
                    other => {
                        ctx.blocking(
                            "rule_provider_entry_unsupported",
                            "rule-providers",
                            format!("规则集 {value} 含不支持的条目类型 {other}"),
                        );
                        continue;
                    }
                };
                if normalize_rule_value(sub_kind, sub_parts[1]).is_err() {
                    continue;
                }
                let entry_no_resolve = sub_parts[2..]
                    .iter()
                    .any(|param| param.eq_ignore_ascii_case("no-resolve"))
                    || (no_resolve && sub_kind == RuleKind::IpCidr);
                expanded.push(Rule {
                    id: generate_id("rule"),
                    kind: sub_kind,
                    value: sub_parts[1].to_owned(),
                    target: target.clone(),
                    no_resolve: entry_no_resolve && matches!(sub_kind, RuleKind::IpCidr),
                    enabled: true,
                });
            }
            return RuleConversion::Expanded(expanded);
        }
        let _ = provider_names;
        ctx.blocking(
            "rule_provider_remote_unsupported",
            field,
            format!("RULE-SET {value} 没有内联数据（远程/文件规则集在 M1 不会自动拉取），无法生效"),
        );
        return RuleConversion::Ignored;
    }
    let mut mapped_rule_set: Option<String> = None;
    let kind = match kind_token.as_str() {
        "DOMAIN" => Some(RuleKind::Domain),
        "DOMAIN-SUFFIX" => Some(RuleKind::DomainSuffix),
        "DOMAIN-KEYWORD" => Some(RuleKind::DomainKeyword),
        "IP-CIDR" | "IP-CIDR6" => Some(RuleKind::IpCidr),
        "PROCESS-NAME" => Some(RuleKind::ProcessName),
        "PROCESS-PATH" => Some(RuleKind::ProcessPath),
        "DST-PORT" => {
            mapped_rule_set = None;
            Some(RuleKind::Port)
        }
        "GEOIP" | "GEOIP6" => {
            let category = value.to_ascii_lowercase();
            let builtin = match category.as_str() {
                "cn" => Some(crate::builtin::BUILTIN_CN_CIDR),
                "private" | "lan" => Some(crate::builtin::BUILTIN_PRIVATE_CIDR),
                _ => None,
            };
            match builtin {
                Some(id) => {
                    mapped_rule_set = Some(id.to_owned());
                    Some(RuleKind::RuleSet)
                }
                None => {
                    ctx.blocking(
                        "geoip_data_missing",
                        field,
                        format!(
                            "规则 {line} 使用的 GeoIP 分类 {value} 未内置（仅内置 CN 与 PRIVATE 数据）"
                        ),
                    );
                    return RuleConversion::Ignored;
                }
            }
        }
        "GEOSITE" => {
            let category = value.to_ascii_lowercase();
            match category.as_str() {
                "cn" | "geolocation-cn" => {
                    mapped_rule_set = Some(crate::builtin::BUILTIN_CN_DOMAINS.to_owned());
                    Some(RuleKind::RuleSet)
                }
                _ => {
                    ctx.blocking(
                        "geosite_data_missing",
                        field,
                        format!("规则 {line} 使用的 GeoSite 分类 {value} 未内置（仅内置 CN）"),
                    );
                    return RuleConversion::Ignored;
                }
            }
        }
        "AND" | "OR" | "NOT" | "SRC-IP-CIDR" | "SRC-PORT" | "IN-PORT" | "IN-TYPE" | "IN-USER"
        | "IN-NAME" | "UID" | "SUB-RULE" | "COMPLEX" => {
            ctx.blocking(
                "rule_type_unsupported",
                field,
                format!("规则类型 {kind_token} 在 M1 不支持（无法保证分流一致）"),
            );
            return RuleConversion::Ignored;
        }
        other => {
            ctx.blocking(
                "rule_type_unsupported",
                field,
                format!("规则类型 {other} 未识别"),
            );
            return RuleConversion::Ignored;
        }
    };
    let mut no_resolve_param = false;
    for param in &parts[3..] {
        if param.is_empty() {
            continue;
        }
        if param.eq_ignore_ascii_case("no-resolve") {
            no_resolve_param = true;
        } else {
            ctx.blocking(
                "rule_param_unsupported",
                field,
                format!("规则参数 {param} 在 M1 不支持"),
            );
            return RuleConversion::Ignored;
        }
    }
    let kind = kind.expect("matched above");
    if matches!(kind, RuleKind::ProcessName | RuleKind::ProcessPath) {
        let target = match resolve_rule_target(
            target_text,
            name_to_node,
            group_name_to_id,
            unsupported_proxy_reasons,
            unsupported_group_names,
            provider_names,
            ctx,
            field,
        ) {
            Some(target) => target,
            None => return RuleConversion::Ignored,
        };
        let normalized = match normalize_rule_value(kind, value) {
            Ok(value) => value,
            Err(message) => {
                ctx.warning(
                    "invalid_rule_ignored",
                    field,
                    format!("{message}：{}，已忽略该规则", truncate(line)),
                );
                return RuleConversion::Ignored;
            }
        };
        // PROCESS-NAME stays a global rule in its original position. The
        // gateway matches it against the attributed local process name; it is
        // never promoted into a higher-priority per-app ingress policy.
        return RuleConversion::Rule(Rule {
            id: generate_id("rule"),
            kind,
            value: normalized,
            target,
            no_resolve: false,
            enabled: true,
        });
    }
    if no_resolve_param && !matches!(kind, RuleKind::IpCidr | RuleKind::RuleSet) {
        ctx.info(
            "rule_no_resolve_ignored",
            field,
            format!(
                "规则 {} 的 no-resolve 仅对 IP 类规则有效，已忽略",
                truncate(line)
            ),
        );
    }
    let no_resolve = no_resolve_param && matches!(kind, RuleKind::IpCidr | RuleKind::RuleSet);
    let normalized_value = mapped_rule_set.as_deref().unwrap_or(value);
    let normalized = match normalize_rule_value(kind, normalized_value) {
        Ok(value) => value,
        Err(message) => {
            ctx.warning(
                "invalid_rule_ignored",
                field,
                format!("{message}：{}，已忽略该规则", truncate(line)),
            );
            return RuleConversion::Ignored;
        }
    };
    let value_len_limit = if kind == RuleKind::ProcessPath {
        crate::config::MAX_PROCESS_PATH_LEN
    } else {
        MAX_RULE_VALUE_LEN
    };
    if normalized.chars().count() > value_len_limit {
        ctx.blocking("invalid_rule", field, "规则值过长");
        return RuleConversion::Ignored;
    }
    let target = match resolve_rule_target(
        target_text,
        name_to_node,
        group_name_to_id,
        unsupported_proxy_reasons,
        unsupported_group_names,
        provider_names,
        ctx,
        field,
    ) {
        Some(target) => target,
        None => return RuleConversion::Ignored,
    };
    RuleConversion::Rule(Rule {
        id: generate_id("rule"),
        kind,
        value: normalized,
        target,
        no_resolve,
        enabled: true,
    })
}

#[allow(clippy::too_many_arguments)]
fn resolve_rule_target(
    text: &str,
    name_to_node: &std::collections::BTreeMap<String, String>,
    group_name_to_id: &std::collections::BTreeMap<String, String>,
    unsupported_proxy_reasons: &std::collections::BTreeMap<String, String>,
    unsupported_group_names: &std::collections::BTreeSet<String>,
    provider_names: &std::collections::BTreeSet<String>,
    ctx: &mut ImportContext,
    field: &str,
) -> Option<Target> {
    match text {
        "DIRECT" => Some(Target::Direct),
        "REJECT" | "REJECT-DROP" => Some(Target::Reject),
        "PASS" => {
            ctx.blocking(
                "rule_target_unsupported",
                field,
                "规则目标 PASS 在 M1 不支持",
            );
            None
        }
        other => {
            if let Some(node_id) = name_to_node.get(other) {
                Some(Target::Outbound {
                    id: node_id.clone(),
                })
            } else if let Some(group_id) = group_name_to_id.get(other) {
                Some(Target::Group {
                    id: group_id.clone(),
                })
            } else if unsupported_proxy_reasons.contains_key(other) {
                ctx.blocking(
                    "unsupported_protocol_reference",
                    field,
                    format!("规则目标 {other} 是不支持协议的节点，无法生效"),
                );
                None
            } else if unsupported_group_names.contains(other) {
                ctx.blocking(
                    "rule_target_unresolved",
                    field,
                    format!("规则目标 {other} 是不支持类型的策略组，无法生效"),
                );
                None
            } else if provider_names.contains(other) {
                ctx.blocking(
                    "provider_group_reference",
                    field,
                    format!("规则目标 {other} 是未导入的提供者，无法生效"),
                );
                None
            } else {
                ctx.blocking(
                    "rule_target_unresolved",
                    field,
                    format!("规则目标 {other} 不存在"),
                );
                None
            }
        }
    }
}

fn truncate(line: &str) -> String {
    let mut text: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        text.push('…');
    }
    text
}

fn convert_dns(value: &Value, dns: &mut DnsConfig, ctx: &mut ImportContext) {
    let Some(map) = value.as_object() else {
        ctx.warning("dns_behavior_difference", "dns", "dns 不是映射，已忽略");
        return;
    };
    if yaml_bool(map, "enable") == Some(false) {
        ctx.info("metadata_only", "dns", "dns.enable=false，保持原生系统 DNS");
        return;
    }
    let mut server_index = 0usize;
    let mut server_ids: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut add_servers = |entries: &[String], ctx: &mut ImportContext, dns: &mut DnsConfig| {
        for entry in entries {
            let raw = entry.trim();
            if raw.is_empty() {
                continue;
            }
            match parse_dns_server_entry(raw) {
                Some((protocol, address)) => {
                    server_index += 1;
                    let id = format!("dns_{server_index}");
                    server_ids.insert(raw.to_owned(), id.clone());
                    dns.servers.push(DnsServer {
                        id,
                        name: format!("DNS {server_index}"),
                        protocol,
                        address,
                        via: None,
                    });
                }
                None => {
                    ctx.warning(
                        "dns_behavior_difference",
                        "dns",
                        format!(
                            "DNS 服务器地址 {raw} 在 M1 不支持（已忽略，此项可能造成解析路径差异）"
                        ),
                    );
                }
            }
        }
    };
    if let Some(nameservers) = yaml_sequence(map, "nameserver") {
        let entries: Vec<String> = nameservers.iter().filter_map(yaml_string).collect();
        add_servers(&entries, ctx, dns);
    }
    if let Some(fallback) = yaml_sequence(map, "fallback") {
        let entries: Vec<String> = fallback.iter().filter_map(yaml_string).collect();
        if !entries.is_empty() {
            add_servers(&entries, ctx, dns);
            ctx.warning(
                "dns_behavior_difference",
                "dns.fallback",
                "fallback DNS 已并入原生 DNS 服务器列表；fallback-filter 的按地区切换策略未复刻",
            );
        }
    }
    if !dns.servers.is_empty() {
        dns.default_route = DnsRoute::Direct;
    }
    if let Some(policies) = map.get("nameserver-policy") {
        if let Some(policy_map) = policies.as_object() {
            for (key, value) in policy_map {
                let suffix = key.clone();
                let target_server = match value {
                    Value::String(text) => Some(text.clone()),
                    Value::Array(items) => items.first().and_then(yaml_string),
                    _ => None,
                };
                let Some(target_server) = target_server else {
                    ctx.blocking(
                        "dns_policy_unsupported",
                        "dns.nameserver-policy",
                        format!("nameserver-policy 项 {suffix} 无法转换"),
                    );
                    continue;
                };
                if suffix.contains('*') || suffix.contains(',') {
                    ctx.blocking(
                        "dns_policy_unsupported",
                        "dns.nameserver-policy",
                        format!("nameserver-policy 项 {suffix} 包含 M1 不支持的匹配语法"),
                    );
                    continue;
                }
                match server_ids.get(&target_server) {
                    Some(server_id) => {
                        let cleaned = suffix.trim().trim_start_matches('.').trim_end_matches('.');
                        if !cleaned.is_empty() {
                            dns.split.push(DnsSplitRule {
                                suffix: cleaned.to_ascii_lowercase(),
                                server_id: server_id.clone(),
                            });
                        }
                    }
                    None => ctx.blocking(
                        "dns_policy_unsupported",
                        "dns.nameserver-policy",
                        format!("nameserver-policy 项 {suffix} 引用了未转换的 DNS 服务器 {target_server}"),
                    ),
                }
            }
        }
    }
    if let Some(mode) = yaml_str(map, "enhanced-mode") {
        if mode.eq_ignore_ascii_case("fake-ip") {
            ctx.warning(
                "dns_fake_ip_unsupported",
                "dns.enhanced-mode",
                "检测到 fake-ip；M1 默认不启用 Fake-IP（代理路径域名由出口解析；TUN 未启用），仅记录为元数据",
            );
        } else if !mode.eq_ignore_ascii_case("redir-host") {
            ctx.warning(
                "dns_behavior_difference",
                "dns.enhanced-mode",
                format!("enhanced-mode {mode} 在 M1 不支持，按系统解析处理"),
            );
        }
    }
    for key in [
        "fallback-filter",
        "proxy-server-nameserver",
        "direct-nameserver",
        "direct-nameserver-follow-policy",
        "respect-rules",
        "fake-ip-range",
        "fake-ip-filter",
        "listen",
        "ipv6",
        "default-nameserver",
        "cache-algorithm",
        "use-hosts",
        "use-system-hosts",
        "search",
    ] {
        if map.get(key).is_some() {
            ctx.warning(
                "dns_behavior_difference",
                format!("dns.{key}"),
                format!("dns.{key} 为外部配置字段，M1 未逐项复刻，已记录为行为差异"),
            );
        }
    }
    let _ = &server_ids;
}

fn parse_dns_server_entry(raw: &str) -> Option<(DnsServerProtocol, String)> {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("https://") {
        let url = format!("https://{rest}");
        if url.len() <= 512 && !url.chars().any(|c| c.is_whitespace()) {
            return Some((DnsServerProtocol::Doh, url));
        }
        return None;
    }
    if let Some(rest) = raw.strip_prefix("tls://") {
        let address = rest.split('#').next().unwrap_or(rest).trim().to_owned();
        if !address.is_empty()
            && !address.contains('/')
            && !address.chars().any(|c| c.is_whitespace())
        {
            return Some((DnsServerProtocol::Dot, address));
        }
        return None;
    }
    if let Some(rest) = raw.strip_prefix("tcp://") {
        let address = rest.split('#').next().unwrap_or(rest).trim().to_owned();
        if !address.is_empty()
            && !address.contains('/')
            && !address.chars().any(|c| c.is_whitespace())
        {
            return Some((DnsServerProtocol::Tcp, address));
        }
        return None;
    }
    if let Some(rest) = raw.strip_prefix("udp://") {
        let address = rest.split('#').next().unwrap_or(rest).trim().to_owned();
        if !address.is_empty()
            && !address.contains('/')
            && !address.chars().any(|c| c.is_whitespace())
        {
            return Some((DnsServerProtocol::Udp, address));
        }
        return None;
    }
    if raw.contains("://") {
        return None;
    }
    let address = raw.split('#').next().unwrap_or(raw).trim();
    if address.is_empty()
        || address.len() > 255
        || address.chars().any(|c| c.is_whitespace() || c.is_control())
        || address.contains('/')
    {
        return None;
    }
    // Accept IP or hostname with optional :port.
    Some((DnsServerProtocol::Udp, address.to_owned()))
}

// ── URI list / base64 subscription import ──────────────────────

/// Import a subscription payload: Clash YAML, base64-encoded URI list, or a
/// plain URI list. Returns a bundle whose profile contains only nodes/groups
/// (`proxies`/`proxy-groups`), plus compatibility issues.
pub fn import_subscription_payload(
    payload: &str,
    options: &ImportOptions,
) -> NetworkResult<ImportedBundle> {
    let trimmed = payload.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(NetworkError::invalid("订阅内容为空"));
    }
    if looks_like_clash_yaml(trimmed) {
        return import_clash_yaml(trimmed, options);
    }
    let decoded = decode_base64_subscription(trimmed).unwrap_or_else(|| trimmed.to_owned());
    let decoded_trimmed = decoded.trim();
    if looks_like_clash_yaml(decoded_trimmed) {
        return import_clash_yaml(decoded_trimmed, options);
    }
    import_uri_list(decoded_trimmed, options)
}

pub(crate) fn looks_like_clash_yaml(text: &str) -> bool {
    // Real subscriptions often start with a long `dns:`/`hosts:` block before
    // `proxies:`, so detect top-level Clash keys anywhere near the start
    // instead of only the first few lines.
    text.lines().take(600).any(|line| {
        if line.starts_with([' ', '\t', '#']) {
            return false;
        }
        let trimmed = line.trim_end();
        [
            "proxies:",
            "proxy-groups:",
            "proxy-providers:",
            "rules:",
            "rule-providers:",
            "mixed-port:",
            "socks-port:",
            "dns:",
            "hosts:",
        ]
        .iter()
        .any(|key| trimmed == *key || trimmed.starts_with(&format!("{key} ")))
    })
}

pub(crate) fn decode_base64_subscription(text: &str) -> Option<String> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() || compact.len() > MAX_IMPORT_BYTES * 2 {
        return None;
    }
    let engines: [base64::engine::GeneralPurpose; 2] = [
        base64::engine::general_purpose::STANDARD,
        base64::engine::general_purpose::URL_SAFE,
    ];
    for engine in &engines {
        if let Ok(bytes) = engine.decode(&compact) {
            if let Ok(text) = String::from_utf8(bytes) {
                if text.contains("://") || text.contains("proxies:") {
                    return Some(text);
                }
            }
        }
    }
    let padded = pad_base64(&compact);
    for engine in &engines {
        if let Ok(bytes) = engine.decode(&padded) {
            if let Ok(text) = String::from_utf8(bytes) {
                if text.contains("://") || text.contains("proxies:") {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn pad_base64(text: &str) -> String {
    let mut value = text.replace('-', "+").replace('_', "/");
    let remainder = value.len() % 4;
    if remainder > 0 {
        value.push_str(&"=".repeat(4 - remainder));
    }
    value
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (
                (bytes[index + 1] as char).to_digit(16),
                (bytes[index + 2] as char).to_digit(16),
            ) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn import_uri_list(text: &str, options: &ImportOptions) -> NetworkResult<ImportedBundle> {
    let mut ctx = ImportContext::new(options);
    let mut profile = Profile {
        id: options
            .profile_id
            .clone()
            .unwrap_or_else(|| generate_id("profile")),
        name: if options.profile_name.trim().is_empty() {
            "订阅节点".to_owned()
        } else {
            options.profile_name.trim().to_owned()
        },
        ..Profile::default()
    };
    profile.import_issues.clear();
    let now = now_ms();
    profile.created_at_ms = now;
    profile.updated_at_ms = now;

    let mut seen_names = std::collections::BTreeSet::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let field = format!("uri[{index}]");
        let (scheme, rest) = match line.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => {
                ctx.warning("uri_invalid", &field, "无法识别的订阅条目，未导入");
                continue;
            }
        };
        if !matches!(
            scheme.as_str(),
            "ss" | "trojan" | "anytls" | "socks5" | "socks" | "http" | "https"
        ) {
            let known_unsupported = matches!(
                scheme.as_str(),
                "vmess"
                    | "vless"
                    | "ssr"
                    | "hysteria"
                    | "hysteria2"
                    | "hy2"
                    | "tuic"
                    | "wireguard"
                    | "wg"
            );
            ctx.issue(
                IssueSeverity::Warning,
                "proxy_unsupported_protocol",
                &field,
                if known_unsupported {
                    format!("协议 {scheme} 已识别但自研内核 M1 未实现运行时，未导入（不可用）")
                } else {
                    format!("协议 {scheme} 在 M1 不支持，已跳过")
                },
            );
            if let Some(name) = uri_display_name(&scheme, rest) {
                ctx.unsupported_nodes.push(name);
            }
            continue;
        }
        match convert_uri(
            &scheme,
            rest,
            &field,
            &mut ctx,
            &mut profile.nodes,
            &mut seen_names,
        ) {
            Ok(()) => {}
            Err(message) => {
                ctx.warning("uri_invalid", &field, format!("订阅条目无效：{message}"));
            }
        }
        if profile.nodes.len() >= MAX_NODES {
            ctx.blocking("too_many_nodes", "uri", "订阅节点数量超过上限");
            break;
        }
    }

    if profile.nodes.is_empty()
        && !ctx
            .issues
            .iter()
            .any(|issue| issue.severity == IssueSeverity::Blocking)
    {
        ctx.blocking(
            "subscription_no_supported_nodes",
            "nodes",
            "订阅中没有受支持的节点（当前支持 HTTP / HTTPS / SOCKS5 / Shadowsocks / Trojan / AnyTLS）",
        );
    }
    crate::config::ensure_default_groups(&mut profile);
    profile.import_issues.clear();
    profile.import_issues.extend(ctx.issues.iter().cloned());
    let report = ImportReport {
        source: if profile.nodes.len() == 1 && profile.nodes[0].source == "outline" {
            "outline".to_owned()
        } else {
            "subscription".to_owned()
        },
        issues: ctx.issues.clone(),
        converted_nodes: profile.nodes.len(),
        converted_groups: profile.groups.len(),
        converted_rules: profile.rules.len(),
        unsupported_nodes: ctx.unsupported_nodes.clone(),
        unsupported_sections: ctx.unsupported_sections.clone(),
    };
    Ok(ImportedBundle {
        profile,
        pending_secrets: ctx.pending_secrets,
        report,
    })
}

fn uri_display_name(scheme: &str, rest: &str) -> Option<String> {
    let _ = scheme;
    rest.rsplit('#')
        .next()
        .map(percent_decode)
        .filter(|s| !s.is_empty())
}

fn convert_uri(
    scheme: &str,
    rest: &str,
    field: &str,
    ctx: &mut ImportContext,
    nodes: &mut Vec<ProxyNode>,
    seen_names: &mut std::collections::BTreeSet<String>,
) -> Result<(), String> {
    let (body, fragment) = match rest.split_once('#') {
        Some((body, fragment)) => (body, Some(percent_decode(fragment))),
        None => (rest, None),
    };
    let label_from_fragment = fragment.filter(|value| !value.trim().is_empty());
    let mut name = label_from_fragment
        .clone()
        .unwrap_or_else(|| format!("订阅节点 {}", nodes.len() + 1));
    if !seen_names.insert(name.clone()) {
        let unique = format!("{name} ({})", nodes.len() + 1);
        seen_names.insert(unique.clone());
        name = unique;
    }
    match scheme {
        "ss" => {
            // Static Outline access keys share the `ss://` form (SIP002 or the
            // legacy whole-link Base64 form). Parsing and compatibility checks
            // live in `outline` so the same rules apply everywhere.
            let key = match crate::outline::parse_ss_access_key(&format!("ss://{rest}")) {
                Ok(key) => key,
                Err(error) => {
                    let message = format!("节点 {name}：{}", error.message);
                    match error.code.as_str() {
                        "outline_unsupported_transport" => {
                            ctx.blocking("unsupported_transport", field, message);
                        }
                        "outline_unsupported_cipher" => {
                            ctx.blocking("unsupported_cipher", field, message);
                        }
                        _ => return Err(error.message),
                    }
                    return Ok(());
                }
            };
            let label = key.name.clone().unwrap_or_else(|| name.clone());
            let source = if key.outline_flag {
                "outline"
            } else {
                "subscription"
            };
            let mut node = ctx.build_node(
                field,
                ProxyProtocol::Shadowsocks,
                label,
                key.host.clone(),
                key.port,
                Some(key.method.clone()),
                None,
                false,
                Some(key.password.to_string()),
                source,
            );
            if key.outline_flag {
                node.tags.push("Outline".to_owned());
            }
            nodes.push(node);
        }
        "trojan" => {
            let (userinfo, hostport) = body
                .split_once('@')
                .ok_or_else(|| "Trojan URI 缺少密码@主机".to_owned())?;
            let password = percent_decode(userinfo);
            let decoded_hostport = percent_decode(hostport);
            let (host, port, query) = split_host_port_with_query(&decoded_hostport)?;
            let params = parse_query(&query);
            let tls_insecure = params
                .get("allowInsecure")
                .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE"))
                || params.contains_key("insecure");
            if tls_insecure {
                ctx.warning(
                    "tls_verification_disabled",
                    field,
                    format!("节点 {name} 设置 allowInsecure/insecure：该节点出站不校验上游 TLS 证书（存在中间人风险）"),
                );
            }
            if let Some(transport) = params.get("type") {
                if !transport.eq_ignore_ascii_case("tcp") && !transport.is_empty() {
                    ctx.blocking(
                        "unsupported_transport",
                        field,
                        format!("节点 {name} 使用 {transport} 传输，M1 不支持"),
                    );
                }
            }
            let sni = params
                .get("sni")
                .or_else(|| params.get("peer"))
                .filter(|value| !value.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| host.clone());
            let node = ctx.build_node(
                field,
                ProxyProtocol::Trojan,
                name.clone(),
                host,
                port,
                None,
                Some(sni),
                tls_insecure,
                Some(password),
                "subscription",
            );
            nodes.push(node);
        }
        "anytls" => {
            let (userinfo, hostport) = body
                .split_once('@')
                .ok_or_else(|| "AnyTLS URI 缺少密码@主机".to_owned())?;
            let password = percent_decode(userinfo);
            let decoded_hostport = percent_decode(hostport);
            let (host, port, query) = split_host_port_with_query(&decoded_hostport)?;
            let params = parse_query(&query);
            let tls_insecure = params
                .get("allowInsecure")
                .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE"))
                || params
                    .get("insecure")
                    .is_some_and(|value| !matches!(value.as_str(), "0" | "false" | "FALSE"));
            if tls_insecure {
                ctx.warning(
                    "tls_verification_disabled",
                    field,
                    format!("节点 {name} 设置 insecure：该节点出站不校验上游 TLS 证书（存在中间人风险）"),
                );
            }
            if let Some(transport) = params.get("type") {
                if !transport.eq_ignore_ascii_case("tcp") && !transport.is_empty() {
                    ctx.blocking(
                        "unsupported_transport",
                        field,
                        format!("节点 {name} 使用 {transport} 传输，M1 不支持"),
                    );
                }
            }
            let sni = params
                .get("sni")
                .filter(|value| !value.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| host.clone());
            let node = ctx.build_node(
                field,
                ProxyProtocol::AnyTls,
                name.clone(),
                host,
                port,
                None,
                Some(sni),
                tls_insecure,
                Some(password),
                "subscription",
            );
            nodes.push(node);
        }
        "socks5" | "socks" | "http" | "https" => {
            let protocol = match scheme {
                "socks5" | "socks" => ProxyProtocol::Socks5,
                "http" => ProxyProtocol::HttpConnect,
                _ => ProxyProtocol::HttpsProxy,
            };
            let (userinfo, hostport) = match body.rsplit_once('@') {
                Some((left, right)) => (Some(left.to_owned()), right.to_owned()),
                None => (None, body.to_owned()),
            };
            let decoded_hostport = percent_decode(&hostport);
            let (host, port, _query) = split_host_port_with_query(&decoded_hostport)?;
            let secret = userinfo.map(|info| {
                let decoded = percent_decode(&info);
                if decoded.contains(':') {
                    decoded
                } else {
                    format!("{decoded}:")
                }
            });
            let sni = protocol.uses_tls().then(|| host.clone());
            let node = ctx.build_node(
                field,
                protocol,
                name.clone(),
                host,
                port,
                None,
                sni,
                false,
                secret,
                "subscription",
            );
            nodes.push(node);
        }
        _ => unreachable!("checked by caller"),
    }
    Ok(())
}

fn split_host_port_with_query(value: &str) -> Result<(String, u16, String), String> {
    let (hostport, query) = match value.split_once('?') {
        Some((left, right)) => (left, right.to_owned()),
        None => (value, String::new()),
    };
    let hostport = hostport.trim_end_matches('/');
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| "IPv6 地址格式无效".to_owned())?;
        let port = tail
            .strip_prefix(':')
            .ok_or_else(|| "缺少端口".to_owned())?
            .parse::<u16>()
            .map_err(|_| "端口无效".to_owned())?;
        (host.to_owned(), port)
    } else {
        let (host, port) = hostport
            .rsplit_once(':')
            .ok_or_else(|| "缺少端口".to_owned())?;
        let port = port.parse::<u16>().map_err(|_| "端口无效".to_owned())?;
        (host.to_owned(), port)
    };
    if host.trim().is_empty() || port == 0 {
        return Err("主机或端口无效".to_owned());
    }
    Ok((host, port, query))
}

fn parse_query(query: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            map.insert(key.to_owned(), percent_decode(value));
        } else if !pair.is_empty() {
            map.insert(pair.to_owned(), String::new());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(name: &str) -> ImportOptions {
        ImportOptions {
            profile_name: name.to_owned(),
            ..ImportOptions::default()
        }
    }

    const SAMPLE: &str = r#"
mixed-port: 7890
allow-lan: true
mode: rule
ipv6: false
log-level: info
external-controller: 127.0.0.1:9090
dns:
  enable: true
  enhanced-mode: fake-ip
  nameserver:
    - 223.5.5.5
    - https://dns.alidns.com/dns-query
  fallback:
    - tls://dns.google:853
  nameserver-policy:
    "geosite:cn": 223.5.5.5
proxy-providers:
  sub1:
    type: http
    url: https://example.com/sub
proxies:
  - name: "香港 01"
    type: ss
    server: hk.example.com
    port: 443
    cipher: aes-256-gcm
    password: "ss-secret"
    udp: true
  - name: "日本 HTTP"
    type: http
    server: jp.example.com
    port: 8080
    username: user
    password: pass
  - name: "美国 TLS"
    type: https
    server: us.example.com
    port: 443
    username: u
    password: p
    sni: us.example.com
  - name: "Trojan 01"
    type: trojan
    server: tr.example.com
    port: 443
    password: "trojan-secret"
    sni: tr.example.com
  - name: "不支持的 VMess"
    type: vmess
    server: v.example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
proxy-groups:
  - name: "日常"
    type: select
    proxies:
      - "香港 01"
      - "日本 HTTP"
      - DIRECT
  - name: "自动"
    type: url-test
    proxies:
      - "Trojan 01"
      - "美国 TLS"
    url: http://www.gstatic.com/generate_204
    interval: 300
rule-providers:
  ads:
    type: inline
    behavior: domain
    payload:
      - ad.example.com
rules:
  - DOMAIN-SUFFIX,example.org,日常
  - DOMAIN-KEYWORD,ads,REJECT
  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve
  - PROCESS-NAME,curl,自动
  - RULE-SET,ads,REJECT
  - MATCH,自动
"#;

    #[test]
    fn imports_supported_proxy_types_and_converts_groups_and_rules() {
        let bundle = import_clash_yaml(SAMPLE, &opts("样例")).unwrap();
        assert_eq!(bundle.profile.nodes.len(), 4, "vmess must be skipped");
        assert_eq!(
            bundle.report.unsupported_nodes,
            vec!["不支持的 VMess".to_owned()]
        );
        assert!(!bundle.report.has_blocking());
        let protocols: Vec<ProxyProtocol> =
            bundle.profile.nodes.iter().map(|n| n.protocol).collect();
        assert!(protocols.contains(&ProxyProtocol::Shadowsocks));
        assert!(protocols.contains(&ProxyProtocol::HttpConnect));
        assert!(protocols.contains(&ProxyProtocol::HttpsProxy));
        assert!(protocols.contains(&ProxyProtocol::Trojan));

        let ss = bundle
            .profile
            .nodes
            .iter()
            .find(|n| n.label == "香港 01")
            .unwrap();
        assert_eq!(ss.method.as_deref(), Some("aes-256-gcm"));
        assert!(ss.secret_ref.is_some());
        let secrets: Vec<&str> = bundle
            .pending_secrets
            .iter()
            .map(|secret| secret.value.as_str())
            .collect();
        assert!(secrets.contains(&"ss-secret"));
        assert!(secrets.contains(&"user:pass"));
        assert!(secrets.contains(&"trojan-secret"));
        assert!(!format!("{:?}", bundle.pending_secrets).contains("trojan-secret"));

        let groups = &bundle.profile.groups;
        assert_eq!(groups.len(), 2);
        let daily = groups.iter().find(|g| g.name == "日常").unwrap();
        assert_eq!(daily.group_type, GroupType::Select);
        assert_eq!(
            daily.selected.as_deref(),
            daily.members.first().map(String::as_str)
        );
        let auto = groups.iter().find(|g| g.name == "自动").unwrap();
        assert_eq!(auto.group_type, GroupType::UrlTest);
        assert!(auto.selected.is_none());

        assert_eq!(bundle.profile.runtime.mode, RuntimeMode::Rule);
        assert!(!bundle.profile.dns.ipv6);
        assert_eq!(bundle.profile.inbound.mixed_port, 7890);
        assert!(
            !bundle.profile.inbound.allow_lan,
            "allow-lan must never be auto-enabled"
        );
        assert!(!bundle.profile.inbound.system_proxy);
        assert!(!bundle.profile.capture.mitm_enabled);
        assert_eq!(
            bundle.profile.app_policies.len(),
            0,
            "PROCESS-NAME must stay a global rule, not a per-app ingress policy"
        );
        assert_eq!(
            bundle.profile.rules.len(),
            5,
            "PROCESS-NAME keeps its position; RULE-SET expands to one set rule"
        );
        let process_rule = &bundle.profile.rules[3];
        assert_eq!(process_rule.kind, RuleKind::ProcessName);
        assert_eq!(process_rule.value, "curl");
        assert!(matches!(process_rule.target, Target::Group { .. }));
        assert!(bundle
            .profile
            .rule_sets
            .iter()
            .any(|set| set.name == "ads" && set.entries == vec!["ad.example.com".to_owned()]));
        assert!(matches!(
            bundle.profile.runtime.default_target,
            Target::Group { .. }
        ));
        // Warnings stay visible and persisted on the profile.
        assert!(bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| issue.code == "allow_lan_ignored"));
        assert!(bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| issue.code == "dns_fake_ip_unsupported"));
        assert!(bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| issue.code == "external_controller_ignored"));
        // Imported profile must validate (warnings allowed, blocking none).
        assert!(
            bundle.profile.blocking_issues().is_empty(),
            "{:?}",
            bundle.profile.blocking_issues()
        );
    }

    #[test]
    fn unsupported_rule_types_and_geo_rules_block_activation() {
        let yaml = r#"
proxies:
  - name: a
    type: socks5
    server: 127.0.0.1
    port: 1080
rules:
  - GEOIP,US,DIRECT
  - AND,((DOMAIN,a.com),(NETWORK,UDP)),a
  - MATCH,DIRECT
"#;
        let bundle = import_clash_yaml(yaml, &opts("x")).unwrap();
        assert!(bundle.report.has_blocking());
        let codes: Vec<&str> = bundle
            .report
            .issues
            .iter()
            .filter(|issue| issue.is_blocking())
            .map(|issue| issue.code.as_str())
            .collect();
        assert!(codes.contains(&"geoip_data_missing"));
        assert!(codes.contains(&"rule_type_unsupported"));
        assert!(!bundle.profile.blocking_issues().is_empty());
    }

    #[test]
    fn builtin_geo_rules_convert_to_smart_rule_sets() {
        let yaml = r#"
proxies:
  - name: a
    type: socks5
    server: 127.0.0.1
    port: 1080
rules:
  - GEOIP,CN,DIRECT
  - GEOSITE,cn,DIRECT
  - GEOIP,PRIVATE,DIRECT,no-resolve
  - MATCH,a
"#;
        let bundle = import_clash_yaml(yaml, &opts("x")).unwrap();
        assert!(
            bundle.profile.blocking_issues().is_empty(),
            "{:?}",
            bundle.profile.blocking_issues()
        );
        let values: Vec<&str> = bundle
            .profile
            .rules
            .iter()
            .filter(|rule| rule.kind == RuleKind::RuleSet)
            .map(|rule| rule.value.as_str())
            .collect();
        assert!(values.contains(&crate::builtin::BUILTIN_CN_CIDR));
        assert!(values.contains(&crate::builtin::BUILTIN_CN_DOMAINS));
        assert!(values.contains(&crate::builtin::BUILTIN_PRIVATE_CIDR));
        let private_rule = bundle
            .profile
            .rules
            .iter()
            .find(|rule| rule.value == crate::builtin::BUILTIN_PRIVATE_CIDR)
            .expect("GEOIP,PRIVATE rule present");
        assert!(private_rule.no_resolve);
        assert!(!bundle
            .report
            .issues
            .iter()
            .any(|issue| issue.code == "no_resolve_ignored"));
    }

    #[test]
    fn subscription_payload_only_uses_supported_nodes() {
        let yaml = r#"
proxies:
  - name: good
    type: socks5
    server: 127.0.0.1
    port: 1080
  - name: vless-node
    type: vless
    server: b.example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
proxy-groups:
  - name: auto
    type: select
    proxies:
      - vless-node
rules:
  - GEOIP,US,DIRECT
  - MATCH,auto
"#;
        let options = ImportOptions {
            subscription_id: Some("sub_1".to_owned()),
            nodes_only: true,
            ..ImportOptions::default()
        };
        let bundle = import_subscription_payload(yaml, &options).unwrap();
        assert_eq!(bundle.profile.nodes.len(), 1);
        assert!(bundle.profile.nodes[0].label == "good");
        assert!(!bundle.report.has_blocking(), "{:?}", bundle.report.issues);
        assert!(bundle
            .report
            .issues
            .iter()
            .any(|issue| issue.code == "subscription_extra_sections_ignored"));

        let unsupported = "vless://11111111-1111-1111-1111-111111111111@a.example.com:443#node";
        let empty = import_subscription_payload(unsupported, &options).unwrap();
        assert!(empty.report.has_blocking());
        assert!(empty
            .report
            .issues
            .iter()
            .any(|issue| issue.code == "subscription_no_supported_nodes"));
    }

    #[test]
    fn rule_referencing_unsupported_protocol_is_blocking() {
        let yaml = r#"
proxies:
  - name: v
    type: vmess
    server: a.example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
rules:
  - DOMAIN-SUFFIX,example.com,v
  - MATCH,DIRECT
"#;
        let bundle = import_clash_yaml(yaml, &opts("x")).unwrap();
        let blocking: Vec<&ConfigIssue> = bundle
            .report
            .issues
            .iter()
            .filter(|issue| issue.is_blocking())
            .collect();
        assert!(blocking
            .iter()
            .any(|issue| issue.code == "unsupported_protocol_reference"));
    }

    #[test]
    fn skip_cert_verify_is_recorded_per_node_and_remote_rule_provider_is_blocking() {
        let yaml = r#"
proxies:
  - name: t
    type: trojan
    server: a.example.com
    port: 443
    password: p
    skip-cert-verify: true
  - name: a
    type: anytls
    server: b.example.com
    port: 5751
    password: secret
    sni: b.example.com
    skip-cert-verify: true
    udp: true
    client-fingerprint: chrome
rule-providers:
  remote:
    type: http
    behavior: classical
    url: https://example.com/rules.yaml
rules:
  - RULE-SET,remote,DIRECT
  - MATCH,DIRECT
"#;
        let bundle = import_clash_yaml(yaml, &opts("x")).unwrap();
        let blocking: Vec<&str> = bundle
            .report
            .issues
            .iter()
            .filter(|issue| issue.is_blocking())
            .map(|issue| issue.code.as_str())
            .collect();
        assert!(!blocking.contains(&"tls_verification_disable_unsupported"));
        assert!(blocking.contains(&"rule_provider_remote_unsupported"));
        let warnings: Vec<&str> = bundle
            .report
            .issues
            .iter()
            .filter(|issue| !issue.is_blocking())
            .map(|issue| issue.code.as_str())
            .collect();
        assert!(warnings.contains(&"tls_verification_disabled"));
        let node = bundle
            .profile
            .nodes
            .iter()
            .find(|node| node.label == "a")
            .expect("AnyTLS node imported");
        assert_eq!(node.protocol, ProxyProtocol::AnyTls);
        assert!(node.tls_insecure);
        assert_eq!(node.tls_sni.as_deref(), Some("b.example.com"));
    }

    #[test]
    fn single_uri_uses_the_node_without_groups() {
        let uri_list = "anytls://pw@node.example.com:5751?sni=node.example.com&insecure=1#AnyTLS%E8%8A%82%E7%82%B9\n";
        let bundle = import_subscription_payload(uri_list, &opts("订阅")).unwrap();
        assert_eq!(bundle.profile.nodes.len(), 1);
        let node = &bundle.profile.nodes[0];
        assert_eq!(node.protocol, ProxyProtocol::AnyTls);
        assert!(node.tls_insecure);
        assert!(bundle.profile.groups.is_empty());
        assert_eq!(
            bundle.profile.runtime.default_target,
            Target::Outbound {
                id: node.id.clone()
            }
        );
        assert!(crate::compile::compile_profile(&bundle.profile).is_ok());
    }

    #[test]
    fn bounded_limits_reject_oversized_and_deep_documents() {
        let huge = "a".repeat(MAX_IMPORT_BYTES + 1);
        assert_eq!(
            import_clash_yaml(&huge, &opts("x")).unwrap_err().code,
            "network_invalid_configuration"
        );
        let mut deep = String::from("proxies: [");
        for _ in 0..40 {
            deep.push('[');
        }
        for _ in 0..40 {
            deep.push(']');
        }
        deep.push(']');
        let error = import_clash_yaml(&deep, &opts("x")).unwrap_err();
        assert!(
            error.message.contains("嵌套") || error.message.contains("解析"),
            "{error}"
        );
        let not_map = "- just\n- a list\n";
        assert_eq!(
            import_clash_yaml(not_map, &opts("x")).unwrap_err().code,
            "network_invalid_configuration"
        );
    }

    #[test]
    fn subscription_base64_uri_list_parses_supported_schemes() {
        let uri_list = concat!(
            "ss://YWVzLTI1Ni1nY206cGFzcw@ss.example.com:8388#SS%E8%8A%82%E7%82%B9\n",
            "trojan://trojan-pass@tr.example.com:443?sni=tr.example.com#Trojan%E8%8A%82%E7%82%B9\n",
            "socks5://user:pass@1.2.3.4:1080#SOCKS\n",
            "vmess://eyJhZGQiOiJ2LmV4YW1wbGUuY29tIn0=\n"
        );
        let packed = base64::engine::general_purpose::STANDARD.encode(uri_list);
        let bundle = import_subscription_payload(&packed, &opts("订阅")).unwrap();
        assert_eq!(bundle.profile.nodes.len(), 3);
        assert_eq!(bundle.report.unsupported_nodes.len(), 1);
        let labels: Vec<&str> = bundle
            .profile
            .nodes
            .iter()
            .map(|n| n.label.as_str())
            .collect();
        assert!(labels.contains(&"SS节点"));
        assert!(labels.contains(&"Trojan节点"));
        assert!(bundle.profile.blocking_issues().is_empty());
        let ss = bundle
            .profile
            .nodes
            .iter()
            .find(|n| n.protocol == ProxyProtocol::Shadowsocks)
            .unwrap();
        assert_eq!(ss.method.as_deref(), Some("aes-256-gcm"));
        let trojan = bundle
            .profile
            .nodes
            .iter()
            .find(|n| n.protocol == ProxyProtocol::Trojan)
            .unwrap();
        assert_eq!(trojan.tls_sni.as_deref(), Some("tr.example.com"));
        assert_eq!(bundle.pending_secrets.len(), 3);
    }

    #[test]
    fn subscription_refresh_keeps_existing_node_ids_by_natural_key() {
        let yaml1 = r#"
proxies:
  - name: old-name
    type: ss
    server: a.example.com
    port: 443
    cipher: aes-256-gcm
    password: p1
rules:
  - MATCH,DIRECT
"#;
        let first = import_clash_yaml(yaml1, &opts("x")).unwrap();
        let existing = first.profile.nodes.clone();
        let yaml2 = r#"
proxies:
  - name: new-name
    type: ss
    server: a.example.com
    port: 443
    cipher: aes-256-gcm
    password: p1
  - name: added
    type: socks5
    server: b.example.com
    port: 1080
rules:
  - MATCH,DIRECT
"#;
        let options = ImportOptions {
            existing_nodes: existing.clone(),
            subscription_id: Some("sub_1".to_owned()),
            ..opts("x")
        };
        let second = import_clash_yaml(yaml2, &options).unwrap();
        let kept = second
            .profile
            .nodes
            .iter()
            .find(|n| n.label == "new-name")
            .unwrap();
        assert_eq!(
            kept.id, existing[0].id,
            "stable node id must survive rename + refresh"
        );
        assert_eq!(kept.subscription_id.as_deref(), Some("sub_1"));
        assert_eq!(
            second.pending_secrets[0].reference,
            existing[0].secret_ref.clone().unwrap(),
            "existing node secret keeps its reference"
        );
    }

    #[test]
    fn hosts_ip_overrides_convert_and_domain_aliases_warn() {
        let yaml = r#"
mixed-port: 7890
proxies: []
proxy-groups: []
rules:
  - MATCH,DIRECT
hosts:
  CDN.Example.Test.:
    - 10.0.0.8
    - 2001:db8::8
  alias.example.test: other.example.test
  broken.example.test: not-an-ip
"#;
        let bundle = import_clash_yaml(yaml, &opts("hosts")).unwrap();
        assert_eq!(
            bundle.profile.dns.hosts.get("cdn.example.test"),
            Some(&vec!["10.0.0.8".to_owned(), "2001:db8::8".to_owned()])
        );
        assert!(!bundle.profile.dns.hosts.contains_key("alias.example.test"));
        assert!(bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| issue.code == "hosts_alias_unsupported"));
        assert!(!bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| issue.code == "hosts_unsupported"));
    }
    #[test]
    fn ss_uri_imports_outline_websafe_percent_and_rejects_unsupported_params() {
        let credentials = "chacha20-ietf-poly1305:\u{00fb}\u{00ff}??";
        let userinfo = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(credentials);
        assert!(userinfo.contains('-') || userinfo.contains('_'));
        let link = format!("ss://{userinfo}@outline.example:443/?outline=1#Outline%20Home");
        let bundle = import_subscription_payload(&link, &opts("outline")).unwrap();
        assert_eq!(bundle.profile.nodes.len(), 1);
        let node = &bundle.profile.nodes[0];
        assert_eq!(node.label, "Outline Home");
        assert_eq!(node.protocol, ProxyProtocol::Shadowsocks);
        assert_eq!(node.host, "outline.example");
        assert_eq!(node.port, 443);
        assert_eq!(node.method.as_deref(), Some("chacha20-ietf-poly1305"));
        assert_eq!(node.source, "outline");
        assert!(node.tags.iter().any(|tag| tag == "Outline"));
        assert!(!bundle.report.has_blocking(), "{:?}", bundle.report.issues);
        assert_eq!(bundle.report.source, "outline");
        assert_eq!(bundle.pending_secrets.len(), 1);
        assert_eq!(
            bundle.pending_secrets[0].value,
            credentials.split_once(':').unwrap().1
        );

        let plain = import_subscription_payload(
            "ss://aes-256-gcm:pa%40ss%3Aword@outline.example:8388#Plain",
            &opts("plain"),
        )
        .unwrap();
        assert_eq!(plain.profile.nodes.len(), 1);
        assert_eq!(plain.profile.nodes[0].host, "outline.example");
        assert_eq!(
            plain.pending_secrets[0].value, "pa@ss:word",
            "percent-encoded plain userinfo must be decoded"
        );
        assert_eq!(plain.profile.nodes[0].source, "subscription");

        let plugin = import_subscription_payload(
            &format!(
                "ss://{}@outline.example:8388/?plugin=obfs-local%3Bobfs%3Dhttp#Bad",
                base64::engine::general_purpose::STANDARD
                    .encode("chacha20-ietf-poly1305:secret-value")
            ),
            &opts("plugin"),
        )
        .unwrap();
        assert!(plugin.report.has_blocking());
        assert!(
            plugin
                .report
                .issues
                .iter()
                .any(|issue| issue.code == "unsupported_transport"
                    && issue.message.contains("plugin"))
        );
        assert!(
            plugin.profile.nodes.is_empty(),
            "unsupported ss:// parameters must not produce a usable node"
        );

        let unknown = import_subscription_payload(
            &format!(
                "ss://{}@outline.example:8388?udp=true#Bad",
                base64::engine::general_purpose::STANDARD
                    .encode("chacha20-ietf-poly1305:secret-value")
            ),
            &opts("unknown"),
        )
        .unwrap();
        assert!(unknown.report.has_blocking());
        assert!(unknown.profile.nodes.is_empty());

        let cipher = import_subscription_payload(
            &format!(
                "ss://{}@outline.example:8388#Bad",
                base64::engine::general_purpose::STANDARD.encode("aes-256-cfb:secret-value")
            ),
            &opts("cipher"),
        )
        .unwrap();
        assert!(cipher
            .report
            .issues
            .iter()
            .any(|issue| issue.code == "unsupported_cipher"));
        assert!(cipher.profile.nodes.is_empty());
    }

    #[test]
    fn unreferenced_unsupported_shadowsocks_notice_nodes_and_invalid_rules_do_not_block_config() {
        let yaml = r#"
proxies:
  - name: good
    type: socks5
    server: 127.0.0.1
    port: 1080
  - name: "重要通知：如果只显示当前节点"
    type: ss
    server: notice.invalid
    port: 443
    cipher: rc4-md5
    password: notice
    plugin: obfs
    plugin-opts:
      mode: http
proxy-groups:
  - name: G
    type: select
    proxies: [good, "重要通知：如果只显示当前节点"]
rules:
  - DOMAIN-SUFFIX,smartdns节点选择.com,G
  - MATCH,G
"#;
        let bundle = import_clash_yaml(yaml, &opts("notice")).unwrap();
        assert!(!bundle.report.has_blocking(), "{:?}", bundle.report.issues);
        assert_eq!(bundle.profile.nodes.len(), 1);
        assert_eq!(
            bundle.report.unsupported_nodes,
            vec!["重要通知：如果只显示当前节点".to_owned()]
        );
        assert!(bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| { !issue.is_blocking() && issue.code == "proxy_unsupported_cipher" }));
        assert!(bundle
            .profile
            .import_issues
            .iter()
            .any(|issue| { !issue.is_blocking() && issue.code == "invalid_rule_ignored" }));
        assert!(bundle.profile.import_issues.iter().any(|issue| {
            !issue.is_blocking() && issue.code == "group_member_skipped_unsupported"
        }));
        assert_eq!(bundle.profile.groups[0].members.len(), 1);
        // The skipped notice node must never become a fake usable outbound.
        assert!(bundle
            .profile
            .nodes
            .iter()
            .all(|node| node.label != "重要通知：如果只显示当前节点"));
    }

    #[test]
    fn imports_extra_and_2022_shadowsocks_ciphers() {
        use base64::Engine as _;
        let key128 = base64::engine::general_purpose::STANDARD.encode([7u8; 16]);
        let key256 = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
        let yaml = format!(
            "proxies:\n  - name: X\n    type: ss\n    server: a.example.com\n    port: 443\n    cipher: xchacha20-ietf-poly1305\n    password: p\n  - name: Y\n    type: ss\n    server: b.example.com\n    port: 443\n    cipher: 2022-blake3-aes-256-gcm\n    password: {key256}\nrules:\n  - MATCH,X\n"
        );
        let imported = import_subscription_payload(&yaml, &opts("extra")).unwrap();
        assert!(!imported.report.has_blocking());
        assert_eq!(imported.profile.nodes.len(), 2);
        assert_eq!(
            imported.profile.nodes[0].method.as_deref(),
            Some("xchacha20-ietf-poly1305")
        );
        assert_eq!(
            imported.profile.nodes[1].method.as_deref(),
            Some("2022-blake3-aes-256-gcm")
        );
        let uri = base64::engine::general_purpose::STANDARD
            .encode(format!("2022-blake3-aes-128-gcm:{key128}"));
        let via_uri = import_subscription_payload(
            &format!("ss://{uri}@outline.example:8388#Zero"),
            &opts("uri"),
        )
        .unwrap();
        assert!(!via_uri.report.has_blocking());
        assert_eq!(via_uri.profile.nodes.len(), 1);
        assert_eq!(
            via_uri.profile.nodes[0].method.as_deref(),
            Some("2022-blake3-aes-128-gcm")
        );
    }

    #[test]
    fn process_path_and_no_resolve_are_converted_not_dropped() {
        let yaml = "proxies:\n  - name: node1\n    type: socks5\n    server: 127.0.0.1\n    port: 1080\nrule-providers:\n  lan:\n    type: inline\n    behavior: ipcidr\n    payload:\n      - 192.168.0.0/16\nrules:\n  - PROCESS-PATH,/Applications/Google Chrome.app/Contents/MacOS/Google Chrome,node1\n  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve\n  - RULE-SET,lan,DIRECT,no-resolve\n  - DOMAIN-SUFFIX,example.com,DIRECT\n  - MATCH,DIRECT\n";
        let bundle = import_clash_yaml(yaml, &opts("process-path")).unwrap();
        assert!(!bundle.report.has_blocking(), "{:?}", bundle.report.issues);
        let path_rule = bundle
            .profile
            .rules
            .iter()
            .find(|rule| rule.kind == RuleKind::ProcessPath)
            .expect("PROCESS-PATH rule imported");
        assert_eq!(
            path_rule.value,
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        );
        assert_eq!(
            path_rule.target,
            Target::Outbound {
                id: bundle.profile.nodes[0].id.clone()
            }
        );
        let ip_rule = bundle
            .profile
            .rules
            .iter()
            .find(|rule| rule.kind == RuleKind::IpCidr)
            .expect("IP-CIDR rule imported");
        assert!(ip_rule.no_resolve);
        let set_rule = bundle
            .profile
            .rules
            .iter()
            .find(|rule| rule.kind == RuleKind::RuleSet)
            .expect("RULE-SET rule imported");
        assert!(set_rule.no_resolve);
        let domain_rule = bundle
            .profile
            .rules
            .iter()
            .find(|rule| rule.kind == RuleKind::DomainSuffix)
            .expect("domain rule imported");
        assert!(!domain_rule.no_resolve);
        assert!(!bundle.report.issues.iter().any(|issue| {
            issue.code == "no_resolve_ignored" || issue.code == "rule_param_unsupported"
        }));
    }
}
