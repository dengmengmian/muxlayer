//! Compile the native profile into the gateway runtime configuration.
//!
//! This is a pure mapping: native node ids are translated to the gateway's
//! derived outbound ids so application policies keep binding to stable
//! native ids while the gateway keeps its own endpoint-derived registry ids.
//! Nothing here opens sockets or resolves secrets.

use std::collections::{BTreeMap, BTreeSet};

use meshvia_gateway::policy::{
    GatewayGroupConfig, GatewayGroupKind as GwGroupKind, GatewayRuleConfig, GatewayRuleKind,
    GatewayRuleSetConfig, GatewayRuleSetKind, RuleTarget,
};
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{
    AppIngressPolicy, GatewayAppIngressConfig, GatewayConfig, GatewayOutboundConfig,
    GatewayOutboundKind as GwKind,
};

use crate::config::{
    AppPolicyMode, ConfigIssue, DnsRoute, GroupType, NativeConfig, Profile, ProxyProtocol, Rule,
    RuleKind, RuleSetKind, RuntimeMode, Target,
};

#[derive(Debug)]
pub struct CompiledNetwork {
    pub profile_id: String,
    pub profile_revision: u64,
    pub config: GatewayConfig,
    pub node_outbound_ids: BTreeMap<String, String>,
    pub probe_target: Option<ProxyTarget>,
    pub probe_interval_seconds: u32,
}

fn map_protocol(protocol: ProxyProtocol) -> GwKind {
    match protocol {
        ProxyProtocol::HttpConnect => GwKind::HttpConnect,
        ProxyProtocol::HttpsProxy => GwKind::HttpsProxy,
        ProxyProtocol::Socks5 => GwKind::Socks5,
        ProxyProtocol::Shadowsocks => GwKind::Shadowsocks,
        ProxyProtocol::Trojan => GwKind::Trojan,
    }
}

fn map_group_type(kind: GroupType) -> GwGroupKind {
    match kind {
        GroupType::Select => GwGroupKind::Select,
        GroupType::UrlTest => GwGroupKind::UrlTest,
        GroupType::Fallback => GwGroupKind::Fallback,
        GroupType::LoadBalance => GwGroupKind::LoadBalance,
    }
}

fn gateway_rule_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "rule".to_owned()
    } else {
        cleaned
    }
}

fn map_target(
    target: &Target,
    node_ids: &BTreeMap<String, String>,
    group_ids: &BTreeSet<String>,
    issues: &mut Vec<ConfigIssue>,
    field: &str,
) -> Option<RuleTarget> {
    match target {
        Target::Direct => Some(RuleTarget::Direct),
        Target::Reject => Some(RuleTarget::Reject),
        Target::Outbound { id } => match node_ids.get(id) {
            Some(mapped) => Some(RuleTarget::Outbound { id: mapped.clone() }),
            None => {
                issues.push(ConfigIssue::blocking(
                    "target_unresolved",
                    field,
                    format!("引用的节点不存在：{id}"),
                ));
                None
            }
        },
        Target::Group { id } => {
            if group_ids.contains(id) {
                Some(RuleTarget::Group { id: id.clone() })
            } else {
                issues.push(ConfigIssue::blocking(
                    "target_unresolved",
                    field,
                    format!("引用的策略组不可用或已停用：{id}"),
                ));
                None
            }
        }
    }
}

fn map_rules(
    rules: &[Rule],
    node_ids: &BTreeMap<String, String>,
    group_ids: &BTreeSet<String>,
    issues: &mut Vec<ConfigIssue>,
    field_prefix: &str,
) -> Vec<GatewayRuleConfig> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, rule) in rules.iter().enumerate().filter(|(_, rule)| rule.enabled) {
        let field = format!("{field_prefix}[{index}]");
        let kind = match rule.kind {
            RuleKind::Domain => GatewayRuleKind::Domain,
            RuleKind::DomainSuffix => GatewayRuleKind::DomainSuffix,
            RuleKind::DomainKeyword => GatewayRuleKind::DomainKeyword,
            RuleKind::IpCidr => GatewayRuleKind::IpCidr,
            RuleKind::Port => GatewayRuleKind::Port,
            RuleKind::RuleSet => GatewayRuleKind::RuleSet,
            RuleKind::ProcessName => {
                issues.push(ConfigIssue::blocking(
                    "process_rule_global_unsupported",
                    &field,
                    "进程规则只能通过应用策略配置",
                ));
                continue;
            }
        };
        let value = match rule.normalized_value() {
            Ok(value) => value,
            Err(message) => {
                issues.push(ConfigIssue::blocking("rule_invalid", &field, message));
                continue;
            }
        };
        let Some(target) = map_target(&rule.target, node_ids, group_ids, issues, &field) else {
            continue;
        };
        let mut id = gateway_rule_id(&rule.id);
        let base = id.clone();
        let mut suffix = 1;
        while !seen.insert(id.clone()) {
            id = format!("{}_{suffix}", &base[..base.len().min(58)]);
            suffix += 1;
        }
        out.push(GatewayRuleConfig {
            id,
            kind,
            value,
            target,
        });
    }
    out
}

/// Compile the active profile. Validation issues are returned as blocking
/// issues; a non-empty error list means the profile must not be activated.
pub fn compile_profile(profile: &Profile) -> Result<CompiledNetwork, Vec<ConfigIssue>> {
    let mut issues: Vec<ConfigIssue> = profile
        .validate()
        .into_iter()
        .filter(ConfigIssue::is_blocking)
        .collect();
    if !issues.is_empty() {
        return Err(issues);
    }
    if profile.inbound.allow_lan {
        issues.push(ConfigIssue::blocking(
            "lan_proxy_not_supported",
            "inbound.allow_lan",
            "M1 未实现带认证的 LAN 代理，开启 allow_lan 的配置不能生效",
        ));
    }
    if profile.inbound.tun_enabled {
        issues.push(ConfigIssue::blocking(
            "tun_not_implemented",
            "inbound.tun_enabled",
            "M1 通用代理 TUN 尚未完成真机验收，开启 tun 的配置不能生效",
        ));
    }
    if matches!(profile.dns.default_route, DnsRoute::Outbound { .. }) {
        issues.push(ConfigIssue::blocking(
            "dns_outbound_route_unsupported",
            "dns.default_route",
            "M1 不支持经代理出口解析 DNS（请改用系统或直连 DNS）",
        ));
    }
    for (index, server) in profile.dns.servers.iter().enumerate() {
        if server.via.is_some() {
            issues.push(ConfigIssue::blocking(
                "dns_via_outbound_unsupported",
                format!("dns.servers[{index}].via"),
                "M1 不支持经代理出口访问 DNS 服务器",
            ));
        }
    }

    let mut node_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut gateway_outbounds: Vec<GatewayOutboundConfig> = Vec::new();
    for node in &profile.nodes {
        let mut mapped = GatewayOutboundConfig {
            id: String::new(),
            label: node.label.clone(),
            kind: map_protocol(node.protocol),
            endpoint: meshvia_gateway::snapshot::ProxyEndpoint {
                host: node.host.clone(),
                port: node.port,
            },
            method: node.method.clone(),
            secret_reference: node.secret_ref.clone(),
            server_name: node.tls_sni.clone(),
            enabled: node.enabled,
            subscription_id: node.subscription_id.clone(),
        };
        match mapped.derived_id() {
            Ok(id) => {
                mapped.id = id.to_string();
                node_ids.insert(node.id.clone(), mapped.id.clone());
                gateway_outbounds.push(mapped);
            }
            Err(error) => issues.push(ConfigIssue::blocking(
                "node_invalid",
                "nodes",
                format!("节点 {} 配置无效：{error}", node.label),
            )),
        }
    }

    let enabled_groups: BTreeSet<String> = profile
        .groups
        .iter()
        .filter(|group| group.enabled)
        .map(|group| group.id.clone())
        .collect();
    let mut gateway_groups: Vec<GatewayGroupConfig> = Vec::new();
    for group in profile.groups.iter().filter(|group| group.enabled) {
        let mut members = Vec::new();
        for member in &group.members {
            match member.as_str() {
                "direct" | "reject" => members.push(member.clone()),
                other => {
                    if let Some(node) = profile.node(other) {
                        if node.enabled {
                            if let Some(mapped) = node_ids.get(other) {
                                members.push(mapped.clone());
                            }
                        }
                    } else if enabled_groups.contains(other) {
                        members.push(other.to_owned());
                    } else if profile.group(other).is_some() {
                        // Disabled group member: skip, do not silently reference.
                    } else {
                        issues.push(ConfigIssue::blocking(
                            "group_member_unresolved",
                            format!("groups[{}]", group.id),
                            format!("策略组 {} 的成员 {other} 不可用", group.name),
                        ));
                    }
                }
            }
        }
        if members.is_empty() {
            issues.push(ConfigIssue::blocking(
                "group_empty",
                format!("groups[{}]", group.id),
                format!("策略组 {} 启用成员为空", group.name),
            ));
            continue;
        }
        let selected = match group.selected.as_deref() {
            Some(selected) => match selected {
                "direct" | "reject" => Some(selected.to_owned()),
                other => {
                    if let Some(mapped) = node_ids.get(other) {
                        if members.contains(mapped) {
                            Some(mapped.clone())
                        } else {
                            None
                        }
                    } else if enabled_groups.contains(other)
                        && members.iter().any(|member| member == other)
                    {
                        Some(other.to_owned())
                    } else {
                        None
                    }
                }
            },
            None => None,
        };
        if group.group_type == GroupType::Select && group.selected.is_some() && selected.is_none() {
            issues.push(ConfigIssue::blocking(
                "group_selected_unavailable",
                format!("groups[{}].selected", group.id),
                format!(
                    "策略组 {} 当前选择的成员已禁用或不存在，请重新选择",
                    group.name
                ),
            ));
        }
        let final_selected = if group.group_type == GroupType::Select {
            selected.or_else(|| members.first().cloned())
        } else {
            None
        };
        gateway_groups.push(GatewayGroupConfig {
            id: group.id.clone(),
            name: group.name.clone(),
            kind: map_group_type(group.group_type),
            members,
            selected: final_selected,
            interval_seconds: group.interval_seconds,
            timeout_ms: group.timeout_ms,
            tolerance_ms: group.tolerance_ms,
            cooldown_seconds: group.cooldown_seconds,
        });
    }

    let gateway_rule_sets: Vec<GatewayRuleSetConfig> = profile
        .rule_sets
        .iter()
        .map(|set| GatewayRuleSetConfig {
            id: set.id.clone(),
            kind: match set.kind {
                RuleSetKind::Domain => GatewayRuleSetKind::Domain,
                RuleSetKind::IpCidr => GatewayRuleSetKind::IpCidr,
            },
            entries: set.entries.clone(),
        })
        .collect();

    let gateway_rules = map_rules(
        &profile.rules,
        &node_ids,
        &enabled_groups,
        &mut issues,
        "rules",
    );
    let default_target = map_target(
        &profile.runtime.default_target,
        &node_ids,
        &enabled_groups,
        &mut issues,
        "runtime.default_target",
    );

    let mut app_ingresses = Vec::new();
    for policy in profile.app_policies.iter().filter(|policy| policy.enabled) {
        let field = format!("app_policies[{}]", policy.id);
        let ingress_policy = match policy.mode {
            AppPolicyMode::Default | AppPolicyMode::Smart => AppIngressPolicy::Inherit,
            AppPolicyMode::Direct => AppIngressPolicy::Direct,
            AppPolicyMode::Block => AppIngressPolicy::Reject,
            AppPolicyMode::Fixed => {
                let Some(target) = &policy.target else {
                    issues.push(ConfigIssue::blocking(
                        "app_target_missing",
                        &field,
                        format!("应用 {} 缺少固定出口", policy.label),
                    ));
                    continue;
                };
                match map_target(target, &node_ids, &enabled_groups, &mut issues, &field) {
                    Some(mapped) => AppIngressPolicy::Target { target: mapped },
                    None => continue,
                }
            }
            AppPolicyMode::Custom => {
                let rules = map_rules(
                    &policy.rules,
                    &node_ids,
                    &enabled_groups,
                    &mut issues,
                    &format!("{field}.rules"),
                );
                let fallback = match &policy.route_after_rules {
                    Some(target) => {
                        match map_target(target, &node_ids, &enabled_groups, &mut issues, &field) {
                            Some(mapped) => Some(mapped),
                            None => continue,
                        }
                    }
                    None => None,
                };
                AppIngressPolicy::Custom { rules, fallback }
            }
        };
        app_ingresses.push(GatewayAppIngressConfig {
            id: policy.id.clone(),
            app_key: policy.identity_key.clone(),
            label: policy.label.clone(),
            listen_port: 0,
            policy: ingress_policy,
            upload_limit_bps: policy
                .upload_limit_kbps
                .map(|value| u64::from(value) * 1024),
            download_limit_bps: policy
                .download_limit_kbps
                .map(|value| u64::from(value) * 1024),
            max_connections: policy.max_connections,
        });
    }

    if profile.ai_routing.enabled {
        let mut rules = Vec::new();
        for (index, route) in profile.ai_routing.providers.iter().enumerate() {
            let Some(mapped) = map_target(
                &route.target,
                &node_ids,
                &enabled_groups,
                &mut issues,
                &format!("ai_routing.providers[{index}]"),
            ) else {
                continue;
            };
            let host = route
                .host
                .trim()
                .trim_start_matches("*.")
                .trim_start_matches('.')
                .trim_end_matches('.')
                .to_ascii_lowercase();
            rules.push(GatewayRuleConfig {
                id: format!("ai_host_{index}"),
                kind: GatewayRuleKind::DomainSuffix,
                value: host,
                target: mapped,
            });
        }
        let policy = if rules.is_empty() {
            AppIngressPolicy::Inherit
        } else {
            AppIngressPolicy::Custom {
                rules,
                fallback: None,
            }
        };
        app_ingresses.push(GatewayAppIngressConfig {
            id: "ai_gateway".to_owned(),
            app_key: "ai:model-gateway".to_owned(),
            label: "AI 上游".to_owned(),
            listen_port: 0,
            policy,
            upload_limit_bps: None,
            download_limit_bps: None,
            max_connections: Some(256),
        });
    }

    let probe_target = parse_probe_target(&profile.runtime.probe_target);
    if probe_target.is_none() {
        issues.push(ConfigIssue::blocking(
            "probe_target_invalid",
            "runtime.probe_target",
            "探测目标需为 HOST:PORT",
        ));
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    let config = GatewayConfig {
        enabled: true,
        listen_port: profile.inbound.mixed_port,
        default_outbound: None,
        mode: match profile.runtime.mode {
            RuntimeMode::Rule => meshvia_gateway::policy::GatewayMode::Rule,
            RuntimeMode::Global => meshvia_gateway::policy::GatewayMode::Global,
            RuntimeMode::Direct => meshvia_gateway::policy::GatewayMode::Direct,
        },
        rules: gateway_rules,
        default_target: default_target.unwrap_or(RuleTarget::Direct),
        outbounds: gateway_outbounds,
        subscriptions: Vec::new(),
        rule_sets: gateway_rule_sets,
        groups: gateway_groups,
        app_ingresses,
    };
    Ok(CompiledNetwork {
        profile_id: profile.id.clone(),
        profile_revision: profile.revision,
        config,
        node_outbound_ids: node_ids,
        probe_target,
        probe_interval_seconds: profile.runtime.probe_interval_seconds,
    })
}

pub fn parse_probe_target(value: &str) -> Option<ProxyTarget> {
    let trimmed = value.trim();
    let (host, port) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse::<u16>().ok()?;
        (host.to_owned(), port)
    } else {
        let (host, port) = trimmed.rsplit_once(':')?;
        (host.to_owned(), port.parse::<u16>().ok()?)
    };
    if port == 0 {
        return None;
    }
    ProxyTarget::new(host, port).ok()
}

/// Compile the active profile of a full configuration.
pub fn compile_active(config: &NativeConfig) -> Result<CompiledNetwork, Vec<ConfigIssue>> {
    let profile = config.active().ok_or_else(|| {
        vec![ConfigIssue::blocking(
            "no_active_profile",
            "profiles",
            "当前没有激活的网络配置",
        )]
    })?;
    compile_profile(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppPolicy, ProxyGroup, ProxyNode, Rule, RuleSet, RuleSetKind};

    fn sample_profile() -> Profile {
        let mut profile = Profile::default();
        profile.nodes.push(ProxyNode {
            id: "node_a".to_owned(),
            label: "A".to_owned(),
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".to_owned(),
            port: 1080,
            method: None,
            secret_ref: None,
            tls_sni: None,
            credential_fingerprint: None,
            enabled: true,
            favorite: false,
            tags: Vec::new(),
            subscription_id: None,
            source: "manual".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        profile.nodes.push(ProxyNode {
            id: "node_b".to_owned(),
            label: "B".to_owned(),
            protocol: ProxyProtocol::Trojan,
            host: "tr.example.com".to_owned(),
            port: 443,
            method: None,
            secret_ref: Some("node/node_b".to_owned()),
            tls_sni: Some("tr.example.com".to_owned()),
            credential_fingerprint: None,
            enabled: true,
            favorite: false,
            tags: Vec::new(),
            subscription_id: None,
            source: "manual".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        profile.groups.push(ProxyGroup {
            id: "grp".to_owned(),
            name: "组".to_owned(),
            group_type: GroupType::Select,
            members: vec![
                "node_a".to_owned(),
                "node_b".to_owned(),
                "direct".to_owned(),
            ],
            selected: Some("node_b".to_owned()),
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
            enabled: true,
        });
        profile.rule_sets.push(RuleSet {
            id: "rs_ads".to_owned(),
            name: "ads".to_owned(),
            kind: RuleSetKind::Domain,
            entries: vec!["ads.example".to_owned()],
            origin: "inline".to_owned(),
        });
        profile.rules.push(Rule {
            id: "r1".to_owned(),
            kind: RuleKind::DomainSuffix,
            value: "example.com".to_owned(),
            target: Target::Outbound {
                id: "node_a".to_owned(),
            },
            enabled: true,
        });
        profile.rules.push(Rule {
            id: "r2".to_owned(),
            kind: RuleKind::RuleSet,
            value: "rs_ads".to_owned(),
            target: Target::Reject,
            enabled: true,
        });
        profile.runtime.default_target = Target::Group {
            id: "grp".to_owned(),
        };
        profile.app_policies.push(AppPolicy {
            id: "app_a".to_owned(),
            identity_key: "bundle:com.example.app".to_owned(),
            label: "应用".to_owned(),
            mode: AppPolicyMode::Fixed,
            target: Some(Target::Outbound {
                id: "node_b".to_owned(),
            }),
            rules: Vec::new(),
            route_after_rules: None,
            upload_limit_kbps: Some(128),
            download_limit_kbps: None,
            max_connections: Some(4),
            quota_bytes: None,
            quota_period: None,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        profile
    }

    #[test]
    fn compiles_nodes_rules_groups_and_app_ingresses() {
        let profile = sample_profile();
        let compiled = compile_profile(&profile).unwrap();
        assert_eq!(compiled.config.outbounds.len(), 2);
        assert_eq!(compiled.config.groups.len(), 1);
        let group = &compiled.config.groups[0];
        assert_eq!(group.kind, GwGroupKind::Select);
        assert!(group.members.contains(&"direct".to_owned()));
        // Selected member is mapped from the native node id to the derived id.
        assert_eq!(
            group.selected.as_deref(),
            compiled.node_outbound_ids.get("node_b").map(String::as_str)
        );
        assert!(matches!(
            compiled.config.default_target,
            RuleTarget::Group { ref id } if id == "grp"
        ));
        // Rules map targets to derived outbound ids.
        assert!(matches!(
            &compiled.config.rules[0].target,
            RuleTarget::Outbound { id } if Some(id) == compiled.node_outbound_ids.get("node_a")
        ));
        assert_eq!(compiled.config.rule_sets.len(), 1);
        // App ingress carries stable app identity and limits in bytes/s.
        let ingress = &compiled.config.app_ingresses[0];
        assert_eq!(ingress.id, "app_a");
        assert_eq!(ingress.app_key, "bundle:com.example.app");
        assert_eq!(ingress.upload_limit_bps, Some(128 * 1024));
        assert_eq!(ingress.max_connections, Some(4));
        assert!(matches!(
            &ingress.policy,
            AppIngressPolicy::Target { target: RuleTarget::Outbound { id } }
                if Some(id) == compiled.node_outbound_ids.get("node_b")
        ));
        // Compiled gateway config must validate itself.
        compiled.config.validate().unwrap();
        // Node ids are derived, not the native ids.
        assert_ne!(compiled.node_outbound_ids["node_a"], "node_a");
    }

    #[test]
    fn disabled_rules_and_nodes_are_not_routed_and_disabled_lan_or_tun_blocks() {
        let mut profile = sample_profile();
        profile.rules[0].enabled = false;
        let compiled = compile_profile(&profile).unwrap();
        assert_eq!(compiled.config.rules.len(), 1);
        profile.inbound.allow_lan = true;
        profile.inbound.lan_auth_ref = Some("secret:lan".to_owned());
        let issues = compile_profile(&profile).unwrap_err();
        assert!(issues
            .iter()
            .any(|issue| issue.code == "lan_proxy_not_supported"));
        profile.inbound.allow_lan = false;
        profile.inbound.tun_enabled = true;
        let issues = compile_profile(&profile).unwrap_err();
        assert!(issues
            .iter()
            .any(|issue| issue.code == "tun_not_implemented"));
    }

    #[test]
    fn duplicate_endpoints_are_rejected_for_stable_ids() {
        let mut profile = sample_profile();
        let mut duplicate = profile.nodes[0].clone();
        duplicate.id = "node_c".to_owned();
        duplicate.label = "C".to_owned();
        profile.nodes.push(duplicate);
        let issues = compile_profile(&profile).unwrap_err();
        assert!(issues
            .iter()
            .any(|issue| issue.code == "duplicate_node_endpoint"));
    }

    #[test]
    fn probe_target_parser_handles_ipv6_and_rejects_garbage() {
        assert_eq!(
            parse_probe_target("example.com:80").unwrap().authority(),
            "example.com:80"
        );
        assert_eq!(parse_probe_target("[::1]:8080").unwrap().port, 8080);
        assert!(parse_probe_target("nope").is_none());
        assert!(parse_probe_target("example.com:0").is_none());
    }
}
