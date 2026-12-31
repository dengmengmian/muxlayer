//! Subscription management: transactional preview/apply, node diffing and
//! user-bound-preserving updates.
//!
//! A refresh is planned first. The plan only replaces the subscription's own
//! nodes; user rules, groups, favourites and application policies are kept.
//! If the new node set would break an existing reference (for example an app
//! pinned to a removed node), the update is refused and the previous valid
//! configuration stays untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clash::{import_subscription_payload, ImportOptions, ImportedBundle, PendingSecret};
use crate::config::{
    ConfigIssue, IssueSeverity, Profile, ProxyNode, Subscription, SubscriptionUsage, Target,
    MAX_SUBSCRIPTIONS,
};
use crate::error::{NetworkError, NetworkResult};
use crate::outline::{OutlineBundle, OutlineNodeConfig};
use crate::util::{
    generate_id, node_secret_reference, now_ms, rotated_node_secret_reference, secret_fingerprint,
    subscription_secret_reference,
};

pub const MAX_SUBSCRIPTION_URL: usize = 2048;
pub const MAX_SUBSCRIPTION_BYTES: usize = 3 * 1024 * 1024;
pub const SUBSCRIPTION_TIMEOUT: Duration = Duration::from_secs(20);

/// Parse `Subscription-Userinfo: upload=1; download=2; total=3; expire=4`.
pub fn parse_userinfo(value: &str) -> Option<SubscriptionUsage> {
    let mut upload = None;
    let mut download = None;
    let mut total = None;
    let mut expire = None;
    for pair in value.split(';') {
        let Some((key, raw)) = pair.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let raw = raw.trim();
        match key.as_str() {
            "upload" => upload = raw.parse::<u64>().ok(),
            "download" => download = raw.parse::<u64>().ok(),
            "total" => total = raw.parse::<u64>().ok(),
            "expire" => expire = raw.parse::<i64>().ok(),
            _ => {}
        }
    }
    if upload.is_none() && download.is_none() && total.is_none() && expire.is_none() {
        return None;
    }
    Some(SubscriptionUsage {
        upload_bytes: upload.unwrap_or(0),
        download_bytes: download.unwrap_or(0),
        total_bytes: total.unwrap_or(0),
        expire_at: expire,
    })
}

/// Validate a subscription URL and return a sanitized display label (no
/// userinfo, no query string, no token).
pub fn validate_subscription_url(url: &str) -> NetworkResult<String> {
    if url.is_empty() || url.len() > MAX_SUBSCRIPTION_URL {
        return Err(NetworkError::invalid("订阅 URL 长度无效"));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(NetworkError::invalid("订阅 URL 包含非法字符"));
    }
    let parsed = url::Url::parse(url).map_err(|_| NetworkError::invalid("订阅 URL 格式无效"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(NetworkError::invalid("订阅 URL 仅支持 http/https"));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| NetworkError::invalid("订阅 URL 缺少主机名"))?;
    let mut label = format!("{}://{}", parsed.scheme(), host);
    if let Some(port) = parsed.port() {
        label.push_str(&format!(":{port}"));
    }
    // Never include path tokens or query parameters in the display label.
    Ok(label)
}

#[derive(Debug, Clone)]
pub struct FetchedSubscription {
    pub payload: String,
    pub usage: Option<SubscriptionUsage>,
}

/// Fetch a subscription over HTTP(S) with bounded size and time. Error text
/// never includes the URL (it may contain a token).
pub async fn fetch_subscription(url: &str) -> NetworkResult<FetchedSubscription> {
    let trimmed_url = url.trim();
    let _ = validate_subscription_url(trimmed_url)?;
    let client = reqwest::Client::builder()
        .timeout(SUBSCRIPTION_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("too many redirects")
            } else if attempt
                .previous()
                .first()
                .is_some_and(|first| first.scheme() == "https")
                && attempt.url().scheme() != "https"
            {
                attempt.error("redirect must stay on https")
            } else {
                attempt.follow()
            }
        }))
        .user_agent("MuxLayer-Network/2.0")
        .build()
        .map_err(|error| {
            NetworkError::with_detail(
                "subscription_client_failed",
                "无法初始化订阅请求",
                error.without_url().to_string(),
            )
        })?;
    let response = client.get(trimmed_url).send().await.map_err(|error| {
        NetworkError::with_detail(
            "subscription_fetch_failed",
            "订阅请求失败",
            format!(
                "{}；未更新本地节点，保留上一份有效配置",
                error.without_url()
            ),
        )
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(NetworkError::with_detail(
            "subscription_http_error",
            format!("订阅服务器返回 HTTP {status}"),
            "未更新本地节点，保留上一份有效配置",
        ));
    }
    let usage = response
        .headers()
        .get("subscription-userinfo")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_userinfo);
    let mut response = response;
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        NetworkError::with_detail(
            "subscription_fetch_failed",
            "读取订阅内容失败",
            error.without_url().to_string(),
        )
    })? {
        if bytes.len() + chunk.len() > MAX_SUBSCRIPTION_BYTES {
            return Err(NetworkError::invalid("订阅内容超过 3MiB 上限，已拒绝"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let payload = String::from_utf8(bytes)
        .map_err(|_| NetworkError::invalid("订阅内容不是有效的 UTF-8 文本"))?;
    Ok(FetchedSubscription { payload, usage })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubscriptionNodeSummary {
    pub id: String,
    pub label: String,
    pub protocol: String,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubscriptionPreviewSummary {
    pub subscription_id: Option<String>,
    pub name: String,
    pub source_label: String,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub unsupported_nodes: usize,
    pub added_nodes: Vec<SubscriptionNodeSummary>,
    pub updated_nodes: Vec<SubscriptionNodeSummary>,
    pub removed_nodes: Vec<SubscriptionNodeSummary>,
    pub issues: Vec<ConfigIssue>,
    pub blocking: bool,
    pub usage: Option<SubscriptionUsage>,
}

pub struct SubscriptionUpdatePlan {
    pub summary: SubscriptionPreviewSummary,
    /// The profile to save when `summary.blocking` is false. When blocking,
    /// this is the unchanged previous profile.
    pub profile: Profile,
    pub pending_secrets: Vec<PendingSecret>,
    /// Secret references of removed nodes that can be deleted after apply.
    pub removed_secret_refs: Vec<String>,
    pub blocking_issues: Vec<ConfigIssue>,
}

fn summarize(node: &ProxyNode) -> SubscriptionNodeSummary {
    SubscriptionNodeSummary {
        id: node.id.clone(),
        label: node.label.clone(),
        protocol: node.protocol.as_str().to_owned(),
        host: node.host.clone(),
        port: node.port,
    }
}

/// Existing subscription pairs can track provider node changes in place.
pub(crate) fn managed_default_groups(
    profile: &Profile,
    subscription_id: &str,
) -> Option<(String, String)> {
    if profile.groups.len() != 2 {
        return None;
    }
    let node_ids: BTreeSet<&str> = profile
        .nodes
        .iter()
        .filter(|node| node.subscription_id.as_deref() == Some(subscription_id))
        .map(|node| node.id.as_str())
        .collect();
    if node_ids.is_empty() {
        return None;
    }
    let auto = profile.groups.iter().find(|group| {
        group.name == "自动选择"
            && group.group_type == crate::config::GroupType::UrlTest
            && group.members.len() == node_ids.len()
            && group
                .members
                .iter()
                .all(|member| node_ids.contains(member.as_str()))
    })?;
    let select = profile.groups.iter().find(|group| {
        group.name == "节点选择"
            && group.group_type == crate::config::GroupType::Select
            && group.selected.as_deref() == Some(auto.id.as_str())
            && group.members.len() == node_ids.len() + 1
            && group.members.first() == Some(&auto.id)
            && group.members[1..]
                .iter()
                .all(|member| node_ids.contains(member.as_str()))
    })?;
    Some((auto.id.clone(), select.id.clone()))
}

fn find_referenced_nodes(profile: &Profile, removed: &BTreeSet<String>) -> Vec<ConfigIssue> {
    let mut issues = Vec::new();
    if let Target::Outbound { id } = &profile.runtime.default_target {
        if removed.contains(id) {
            issues.push(
                ConfigIssue::blocking(
                    "removed_node_referenced",
                    "runtime.default_target",
                    format!("默认出口引用的节点已被订阅移除：{id}，未更新订阅"),
                )
                .with_id(id.clone()),
            );
        }
    }
    for group in &profile.groups {
        for member in &group.members {
            let node_id = member.strip_prefix("node:").unwrap_or(member);
            if removed.contains(node_id) {
                issues.push(
                    ConfigIssue::blocking(
                        "removed_node_referenced",
                        format!("groups[{}]", group.name),
                        format!("策略组 {} 引用的节点已被订阅移除：{node_id}", group.name),
                    )
                    .with_id(node_id),
                );
            }
        }
    }
    for rule in &profile.rules {
        if let Target::Outbound { id } = &rule.target {
            if removed.contains(id) {
                issues.push(
                    ConfigIssue::blocking(
                        "removed_node_referenced",
                        format!("rules[{}]", rule.id),
                        format!("规则 {} 引用的节点已被订阅移除，未更新订阅", rule.label()),
                    )
                    .with_id(id.clone()),
                );
            }
        }
    }
    for policy in &profile.app_policies {
        let mut targets: Vec<&Target> = Vec::new();
        if let Some(target) = &policy.target {
            targets.push(target);
        }
        if let Some(target) = &policy.route_after_rules {
            targets.push(target);
        }
        for rule in &policy.rules {
            targets.push(&rule.target);
        }
        for target in targets {
            if let Target::Outbound { id } = target {
                if removed.contains(id) {
                    issues.push(
                        ConfigIssue::blocking(
                            "removed_node_referenced",
                            format!("app_policies[{}]", policy.label),
                            format!(
                                "应用 {} 固定绑定的出口已被订阅移除：{id}；不会自动切换到其他节点，未更新订阅",
                                policy.label
                            ),
                        )
                        .with_id(id.clone()),
                    );
                }
            }
        }
    }
    issues
}

/// Plan a subscription update against the current profile. The returned plan
/// never mutates the input profile.
#[allow(clippy::too_many_arguments)]
pub fn plan_subscription_update(
    profile: &Profile,
    subscription_id: Option<&str>,
    name: &str,
    url_ref: &str,
    source_label: &str,
    payload: &str,
    usage: Option<SubscriptionUsage>,
) -> NetworkResult<SubscriptionUpdatePlan> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() || trimmed_name.chars().count() > 64 {
        return Err(NetworkError::invalid("订阅名称需为 1..=64 个字符"));
    }
    let existing_subscription = subscription_id
        .and_then(|id| profile.subscription(id))
        .cloned();
    let id = match existing_subscription.as_ref() {
        Some(existing) => existing.id.clone(),
        None => {
            if profile.subscriptions.len() >= MAX_SUBSCRIPTIONS {
                return Err(NetworkError::invalid("订阅数量超过上限"));
            }
            generate_id("sub")
        }
    };
    let existing_nodes: Vec<ProxyNode> = profile
        .nodes
        .iter()
        .filter(|node| node.subscription_id.as_deref() == Some(id.as_str()))
        .cloned()
        .collect();
    let mut provider_members = existing_subscription
        .as_ref()
        .map(|s| s.provider_members.clone())
        .unwrap_or_default();
    let managed_default = if provider_members.is_empty() {
        managed_default_groups(profile, &id)
    } else {
        None
    };
    let old_by_id: BTreeMap<String, ProxyNode> = existing_nodes
        .iter()
        .map(|node| (node.id.clone(), node.clone()))
        .collect();
    let old_by_natural: BTreeMap<String, ProxyNode> = existing_nodes
        .iter()
        .map(|node| (node.natural_key(), node.clone()))
        .collect();

    // On a fresh subscription profile with no user rules/groups, import the
    // provider's actual rule/DNS configuration too. On refresh and on profiles
    // with existing user rules/groups preserve user routing and DNS.
    let adopt_bundle_config = existing_subscription.is_none()
        && profile.rules.is_empty()
        && profile.rule_sets.is_empty()
        && profile.groups.is_empty();
    let options = ImportOptions {
        profile_id: Some(profile.id.clone()),
        profile_name: profile.name.clone(),
        existing_nodes: existing_nodes.clone(),
        subscription_id: Some(id.clone()),
        nodes_only: !adopt_bundle_config && provider_members.is_empty(),
    };
    let mut bundle: ImportedBundle = import_subscription_payload(payload, &options)?;
    if !options.nodes_only && bundle.report.has_blocking() {
        // The provider config as a whole is not fully convertible. Keep the
        // subscription usable as a node source instead of rejecting it,
        // preserving the previous nodes-only behaviour and surfacing the
        // ignored sections as warnings.
        let fallback = ImportOptions {
            profile_id: Some(profile.id.clone()),
            profile_name: profile.name.clone(),
            existing_nodes: existing_nodes.clone(),
            subscription_id: Some(id.clone()),
            nodes_only: true,
        };
        bundle = import_subscription_payload(payload, &fallback)?;
    }

    // Diff against the previous node set.
    let new_ids: BTreeSet<String> = bundle.profile.nodes.iter().map(|n| n.id.clone()).collect();
    let old_ids: BTreeSet<String> = old_by_id.keys().cloned().collect();
    let removed_ids: BTreeSet<String> = old_ids.difference(&new_ids).cloned().collect();
    let added_nodes: Vec<SubscriptionNodeSummary> = bundle
        .profile
        .nodes
        .iter()
        .filter(|node| !old_by_id.contains_key(&node.id))
        .map(summarize)
        .collect();
    let mut updated_nodes = Vec::new();
    for node in &bundle.profile.nodes {
        if let Some(old) = old_by_id.get(&node.id) {
            if old.label != node.label
                || old.host != node.host
                || old.port != node.port
                || old.method != node.method
                || old.protocol != node.protocol
                || old.tls_sni != node.tls_sni
                || old.credential_fingerprint != node.credential_fingerprint
            {
                updated_nodes.push(summarize(node));
            }
        }
    }
    let unchanged = bundle
        .profile
        .nodes
        .iter()
        .filter(|node| {
            old_by_id.get(&node.id).is_some_and(|old| {
                old.label == node.label
                    && old.host == node.host
                    && old.port == node.port
                    && old.method == node.method
                    && old.protocol == node.protocol
                    && old.tls_sni == node.tls_sni
                    && old.credential_fingerprint == node.credential_fingerprint
            })
        })
        .count();
    let removed_nodes: Vec<SubscriptionNodeSummary> = old_by_id
        .values()
        .filter(|node| removed_ids.contains(&node.id))
        .map(summarize)
        .collect();

    let mut issues = bundle.report.issues.clone();
    let mut blocking_issues: Vec<ConfigIssue> = issues
        .iter()
        .filter(|issue| issue.is_blocking())
        .cloned()
        .collect();
    if bundle.profile.nodes.is_empty()
        && !blocking_issues
            .iter()
            .any(|issue| issue.code == "subscription_no_supported_nodes")
    {
        blocking_issues.push(ConfigIssue::blocking(
            "subscription_no_supported_nodes",
            "nodes",
            "订阅里没有受支持的节点（当前支持 HTTP / SOCKS5 / Shadowsocks / Trojan）",
        ));
    }
    // Duplicate natural keys with nodes outside this subscription.
    let manual_keys: BTreeSet<String> = profile
        .nodes
        .iter()
        .filter(|node| node.subscription_id.as_deref() != Some(id.as_str()))
        .map(ProxyNode::natural_key)
        .collect();
    for node in &bundle.profile.nodes {
        if manual_keys.contains(&node.natural_key()) {
            blocking_issues.push(ConfigIssue::blocking(
                "duplicate_node_endpoint",
                "nodes",
                format!(
                    "订阅节点 {} 与现有节点（相同协议与端点）重复，未更新订阅",
                    node.label
                ),
            ));
        }
    }
    let mut candidate = profile.clone();
    if !provider_members.is_empty() {
        // Rebind nested groups by name while retaining local IDs and selections.
        let mut ids = BTreeMap::new();
        for fresh in &bundle.profile.groups {
            if let Some(old) = profile
                .groups
                .iter()
                .find(|g| g.name == fresh.name && provider_members.contains_key(&g.id))
            {
                ids.insert(fresh.id.clone(), old.id.clone());
            }
        }
        provider_members.retain(|id, members| {
            candidate
                .groups
                .iter()
                .any(|g| &g.id == id && &g.members == members)
        });
        for fresh in &bundle.profile.groups {
            let Some(stable) = ids.get(&fresh.id) else {
                continue;
            };
            let Some(members) = provider_members.get_mut(stable) else {
                continue;
            };
            let Some(group) = candidate.groups.iter_mut().find(|g| &g.id == stable) else {
                continue;
            };
            let remap = |id: &String| ids.get(id).unwrap_or(id).clone();
            group.members = fresh.members.iter().map(remap).collect();
            if group
                .selected
                .as_ref()
                .is_some_and(|id| !group.members.contains(id))
            {
                group.selected = fresh.selected.as_ref().map(remap);
            }
            members.clone_from(&group.members);
        }
    }
    // References to removed nodes from user-owned objects are blocking.
    // Auto-generated default groups are rebuilt instead of blocking refresh.
    if !removed_ids.is_empty() {
        let mut reference_profile = candidate.clone();
        if let Some((auto_id, select_id)) = &managed_default {
            reference_profile
                .groups
                .retain(|group| group.id != *auto_id && group.id != *select_id);
        }
        if let Some(auto) = crate::config::automatic_group(profile, Some(&id)) {
            reference_profile.groups.retain(|group| group.id != auto.id);
        }
        blocking_issues.extend(find_referenced_nodes(&reference_profile, &removed_ids));
    }
    // Additional message for removed nodes (even unreferenced) kept visible.
    if !removed_nodes.is_empty() {
        issues.push(ConfigIssue::warning(
            "subscription_nodes_removed",
            "nodes",
            format!("订阅更新移除了 {} 个节点", removed_nodes.len()),
        ));
    }
    // Preserve natural-key match info for nodes that changed label only.
    for node in &bundle.profile.nodes {
        if old_by_natural.contains_key(&node.natural_key()) && !old_by_id.contains_key(&node.id) {
            // Should not happen because ids are reused; report defensively.
            blocking_issues.push(ConfigIssue::blocking(
                "node_identity_drift",
                "nodes",
                format!("订阅节点 {} 未能保持稳定身份，未更新订阅", node.label),
            ));
        }
    }

    let unsupported_nodes = bundle.report.unsupported_nodes.len();
    let preview = SubscriptionPreviewSummary {
        subscription_id: Some(id.clone()),
        name: trimmed_name.to_owned(),
        source_label: source_label.to_owned(),
        added: added_nodes.len(),
        updated: updated_nodes.len(),
        removed: removed_nodes.len(),
        unchanged,
        unsupported_nodes,
        added_nodes,
        updated_nodes,
        removed_nodes,
        issues: issues.clone(),
        blocking: !blocking_issues.is_empty(),
        usage: usage.clone(),
    };

    if !blocking_issues.is_empty() {
        return Ok(SubscriptionUpdatePlan {
            summary: preview,
            profile: profile.clone(),
            pending_secrets: Vec::new(),
            removed_secret_refs: Vec::new(),
            blocking_issues,
        });
    }

    // Build the candidate profile.
    candidate
        .nodes
        .retain(|node| node.subscription_id.as_deref() != Some(id.as_str()));
    candidate.nodes.extend(bundle.profile.nodes.iter().cloned());
    if let Some((auto_id, select_id)) = &managed_default {
        // Keep all rule, app and provider bindings, including an explicit MATCH,DIRECT.
        for group in &mut candidate.groups {
            if group.id == *auto_id || group.id == *select_id {
                group.members.clear();
                if group.id == *select_id {
                    group.members.push(auto_id.clone());
                }
                group
                    .members
                    .extend(bundle.profile.nodes.iter().map(|node| node.id.clone()));
            }
        }
    } else if adopt_bundle_config
        && !bundle.profile.groups.is_empty()
        && !bundle
            .profile
            .groups
            .iter()
            .any(|g| g.id.starts_with("auto_"))
    {
        // Provider groups already refer to the imported node IDs. Preserve
        // their names, membership, selection and nested rule references.
        candidate.groups = bundle.profile.groups.clone();
        provider_members = candidate
            .groups
            .iter()
            .map(|g| (g.id.clone(), g.members.clone()))
            .collect();
        if profile.nodes.is_empty() {
            candidate.runtime.default_target = bundle.profile.runtime.default_target.clone();
        }
    } else if provider_members.is_empty() {
        crate::config::sync_node_groups(profile, &mut candidate, Some((&id, trimmed_name)));
    }
    if adopt_bundle_config && profile.nodes.is_empty() && !bundle.profile.runtime.smart_defaults {
        candidate.runtime.smart_defaults = false;
        candidate.runtime.imported_match = bundle.profile.runtime.imported_match;
        candidate.runtime.default_target = bundle.profile.runtime.default_target.clone();
        candidate.rules = bundle.profile.rules.clone();
        candidate.rule_sets = bundle.profile.rule_sets.clone();
        candidate.dns = bundle.profile.dns.clone();
    }
    // A new subscription may offer groups, but must not replace a selected
    // local exit with its MATCH rule or the new automatic group.
    if existing_subscription.is_none() && !profile.nodes.is_empty() {
        candidate.runtime.default_target = profile.runtime.default_target.clone();
    }
    let removed_secret_refs: Vec<String> = old_by_id
        .values()
        .filter(|node| removed_ids.contains(&node.id))
        .filter_map(|node| node.secret_ref.clone())
        .collect();
    let now = now_ms();
    let new_subscription = Subscription {
        provider_members,
        id: id.clone(),
        name: trimmed_name.to_owned(),
        kind: existing_subscription
            .as_ref()
            .map(|sub| sub.kind)
            .unwrap_or(crate::config::SubscriptionKind::Clash),
        url_ref: url_ref.to_owned(),
        source_label: source_label.to_owned(),
        enabled: existing_subscription
            .as_ref()
            .map(|sub| sub.enabled)
            .unwrap_or(true),
        auto_refresh: existing_subscription
            .as_ref()
            .map(|sub| sub.auto_refresh)
            .unwrap_or(false),
        refresh_interval_hours: existing_subscription
            .as_ref()
            .map(|sub| sub.refresh_interval_hours)
            .unwrap_or(24),
        updated_at_ms: now,
        last_error: None,
        usage,
        unsupported_nodes,
    };
    if let Some(slot) = candidate.subscriptions.iter_mut().find(|sub| sub.id == id) {
        *slot = new_subscription;
    } else {
        candidate.subscriptions.push(new_subscription);
    }
    // Clear the previous importer issues belonging to this subscription and
    // attach the fresh warnings, tagged with the subscription id so a later
    // refresh replaces them instead of accumulating stale node warnings. The
    // untagged subscription-level branches keep cleaning legacy issues saved by
    // older builds.
    candidate.import_issues.retain(|issue| {
        issue.related_id.as_deref() != Some(id.as_str())
            && !(issue.related_id.is_none()
                && (issue.field.starts_with("subscriptions") || issue.field.starts_with("uri")))
    });
    for issue in bundle.profile.import_issues.iter() {
        if issue.severity != IssueSeverity::Blocking {
            let mut issue = issue.clone();
            issue.related_id = Some(id.clone());
            if !candidate.import_issues.contains(&issue) {
                candidate.import_issues.push(issue);
            }
        }
    }
    candidate.updated_at_ms = now;
    let validation = candidate.blocking_issues();
    if !validation.is_empty() {
        let mut all = blocking_issues;
        all.extend(validation);
        return Ok(SubscriptionUpdatePlan {
            summary: SubscriptionPreviewSummary {
                blocking: true,
                ..preview
            },
            profile: profile.clone(),
            pending_secrets: Vec::new(),
            removed_secret_refs: Vec::new(),
            blocking_issues: all,
        });
    }
    Ok(SubscriptionUpdatePlan {
        summary: preview,
        profile: candidate,
        pending_secrets: bundle.pending_secrets,
        removed_secret_refs,
        blocking_issues: Vec::new(),
    })
}

/// Plan creating or refreshing one dynamic Outline source. The logical node
/// id stays stable across server/port/cipher/password changes so application
/// policies and rules keep pointing at the updated exit.
#[allow(clippy::too_many_arguments)]
pub fn plan_outline_update(
    profile: &Profile,
    existing_id: Option<&str>,
    subscription_id: &str,
    name: &str,
    url_ref: &str,
    source_label: &str,
    bundle: &OutlineBundle,
) -> NetworkResult<SubscriptionUpdatePlan> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() || trimmed_name.chars().count() > 64 {
        return Err(NetworkError::invalid("订阅名称需为 1..=64 个字符"));
    }
    let existing_subscription = match existing_id {
        Some(id) => Some(
            profile
                .subscription(id)
                .cloned()
                .ok_or_else(|| NetworkError::new("subscription_not_found", "订阅不存在"))?,
        ),
        None => None,
    };
    if existing_id.is_none() && profile.subscriptions.len() >= MAX_SUBSCRIPTIONS {
        return Err(NetworkError::invalid("订阅数量超过上限"));
    }
    let id = subscription_id.to_owned();
    let config: &OutlineNodeConfig = &bundle.config;
    let existing_nodes: Vec<ProxyNode> = profile
        .nodes
        .iter()
        .filter(|node| node.subscription_id.as_deref() == Some(id.as_str()))
        .cloned()
        .collect();
    let existing_node = existing_nodes.first().cloned();
    let now = now_ms();
    let node_id = existing_node
        .as_ref()
        .map(|node| node.id.clone())
        .unwrap_or_else(|| generate_id("node"));
    let fingerprint = secret_fingerprint("shadowsocks", config.password.as_str());
    let label = existing_node
        .as_ref()
        .map(|node| node.label.clone())
        .or_else(|| crate::outline::sanitize_name(trimmed_name))
        .unwrap_or_else(|| "Outline 节点".to_owned());
    let existing_matches = existing_node.as_ref().is_some_and(|node| {
        node.protocol == crate::config::ProxyProtocol::Shadowsocks
            && node.host.eq_ignore_ascii_case(&config.host)
            && node.port == config.port
            && node.method.as_deref() == Some(config.method.as_str())
            && node.credential_fingerprint.as_deref() == Some(fingerprint.as_str())
            && node.secret_ref.is_some()
    });
    let mut pending_secrets = Vec::new();
    let mut removed_secret_refs: Vec<String> = Vec::new();
    let secret_ref = if existing_matches {
        existing_node
            .as_ref()
            .and_then(|node| node.secret_ref.clone())
            .unwrap_or_else(|| node_secret_reference(&node_id))
    } else {
        let reference = if existing_node.is_some() {
            rotated_node_secret_reference(&node_id)
        } else {
            node_secret_reference(&node_id)
        };
        pending_secrets.push(PendingSecret {
            reference: reference.clone(),
            value: config.password.to_string(),
        });
        if let Some(old_ref) = existing_node
            .as_ref()
            .and_then(|node| node.secret_ref.clone())
        {
            if old_ref != reference {
                removed_secret_refs.push(old_ref);
            }
        }
        reference
    };
    for node in existing_nodes.iter().skip(1) {
        if let Some(reference) = &node.secret_ref {
            removed_secret_refs.push(reference.clone());
        }
    }
    let mut tags = existing_node
        .as_ref()
        .map(|node| node.tags.clone())
        .unwrap_or_default();
    if !tags.iter().any(|tag| tag == "Outline") {
        tags.push("Outline".to_owned());
    }
    let updated_node = ProxyNode {
        id: node_id.clone(),
        label: label.clone(),
        protocol: crate::config::ProxyProtocol::Shadowsocks,
        host: config.host.clone(),
        port: config.port,
        method: Some(config.method.clone()),
        secret_ref: Some(secret_ref.clone()),
        tls_sni: None,
        tls_insecure: false,
        credential_fingerprint: Some(fingerprint),
        enabled: existing_node
            .as_ref()
            .map(|node| node.enabled)
            .unwrap_or(true),
        favorite: existing_node
            .as_ref()
            .map(|node| node.favorite)
            .unwrap_or(false),
        tags,
        subscription_id: Some(id.clone()),
        source: "outline".to_owned(),
        created_at_ms: existing_node
            .as_ref()
            .map(|node| node.created_at_ms)
            .unwrap_or(now),
        updated_at_ms: if existing_matches {
            existing_node
                .as_ref()
                .map(|node| node.updated_at_ms)
                .unwrap_or(now)
        } else {
            now
        },
    };
    let (added, updated, unchanged, added_nodes, updated_nodes) = match &existing_node {
        None => (1, 0, 0, vec![summarize(&updated_node)], Vec::new()),
        Some(_) if existing_matches && existing_nodes.len() == 1 => {
            (0, 0, 1, Vec::new(), Vec::new())
        }
        Some(_) => (0, 1, 0, Vec::new(), vec![summarize(&updated_node)]),
    };
    let removed_nodes: Vec<SubscriptionNodeSummary> = existing_nodes
        .iter()
        .filter(|node| node.id != node_id)
        .map(summarize)
        .collect();

    let mut candidate = profile.clone();
    candidate
        .nodes
        .retain(|node| node.subscription_id.as_deref() != Some(id.as_str()));
    candidate.nodes.push(updated_node);
    crate::config::sync_node_groups(profile, &mut candidate, Some((&id, trimmed_name)));
    let new_subscription = Subscription {
        provider_members: BTreeMap::new(),
        id: id.clone(),
        name: trimmed_name.to_owned(),
        kind: crate::config::SubscriptionKind::OutlineDynamic,
        url_ref: url_ref.to_owned(),
        source_label: source_label.to_owned(),
        enabled: existing_subscription
            .as_ref()
            .map(|sub| sub.enabled)
            .unwrap_or(true),
        auto_refresh: existing_subscription
            .as_ref()
            .map(|sub| sub.auto_refresh)
            .unwrap_or(true),
        refresh_interval_hours: existing_subscription
            .as_ref()
            .map(|sub| sub.refresh_interval_hours)
            .unwrap_or(24),
        updated_at_ms: now,
        last_error: None,
        usage: None,
        unsupported_nodes: 0,
    };
    if let Some(slot) = candidate.subscriptions.iter_mut().find(|sub| sub.id == id) {
        *slot = new_subscription;
    } else {
        candidate.subscriptions.push(new_subscription);
    }
    let mut issues = bundle.issues.clone();
    candidate
        .import_issues
        .retain(|issue| issue.code != "outline_udp_not_declared");
    for issue in &issues {
        if issue.severity != IssueSeverity::Blocking && !candidate.import_issues.contains(issue) {
            candidate.import_issues.push(issue.clone());
        }
    }
    candidate.updated_at_ms = now;
    let mut blocking_issues: Vec<ConfigIssue> = issues
        .iter()
        .filter(|issue| issue.is_blocking())
        .cloned()
        .collect();
    let validation: Vec<ConfigIssue> = candidate.blocking_issues().into_iter().collect();
    blocking_issues.extend(validation);
    let mut preview = SubscriptionPreviewSummary {
        subscription_id: Some(id.clone()),
        name: trimmed_name.to_owned(),
        source_label: source_label.to_owned(),
        added,
        updated,
        removed: removed_nodes.len(),
        unchanged,
        unsupported_nodes: 0,
        added_nodes,
        updated_nodes,
        removed_nodes,
        issues: issues.clone(),
        blocking: !blocking_issues.is_empty(),
        usage: None,
    };
    if !blocking_issues.is_empty() {
        preview.blocking = true;
        issues.push(ConfigIssue::warning(
            "outline_update_blocked",
            "subscriptions",
            "动态配置更新未通过校验，已保留上一份有效配置",
        ));
        preview.issues = issues;
        return Ok(SubscriptionUpdatePlan {
            summary: preview,
            profile: profile.clone(),
            pending_secrets: Vec::new(),
            removed_secret_refs: Vec::new(),
            blocking_issues,
        });
    }
    removed_secret_refs.sort();
    removed_secret_refs.dedup();
    Ok(SubscriptionUpdatePlan {
        summary: preview,
        profile: candidate,
        pending_secrets,
        removed_secret_refs,
        blocking_issues: Vec::new(),
    })
}

/// Keep subscription usage metadata in an existing subscription without
/// touching nodes (for fetch-only metadata refresh).
pub fn update_subscription_usage(
    profile: &mut Profile,
    subscription_id: &str,
    usage: Option<SubscriptionUsage>,
    error: Option<String>,
) {
    if let Some(subscription) = profile
        .subscriptions
        .iter_mut()
        .find(|sub| sub.id == subscription_id)
    {
        subscription.usage = usage;
        subscription.last_error = error;
    }
}

pub fn subscription_url_ref(subscription_id: &str) -> String {
    subscription_secret_reference(subscription_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clash::import_clash_yaml;
    use crate::config::{
        AppPolicy, AppPolicyMode, GroupType, ProxyGroup, Rule, RuleKind, Subscription,
    };

    fn base_profile() -> Profile {
        Profile::default()
    }

    fn payload(nodes: &[(&str, u16)]) -> String {
        let mut yaml = String::from("proxies:\n");
        for (name, port) in nodes {
            yaml.push_str(&format!(
                "  - name: \"{name}\"\n    type: socks5\n    server: 127.0.0.1\n    port: {port}\n"
            ));
        }
        yaml.push_str("rules:\n  - MATCH,DIRECT\n");
        yaml
    }

    fn add_existing_subscription(profile: &mut Profile, id: &str) -> Vec<ProxyNode> {
        let yaml = payload(&[("旧节点 A", 1081), ("旧节点 B", 1082)]);
        let options = ImportOptions {
            subscription_id: Some(id.to_owned()),
            ..ImportOptions::default()
        };
        let bundle = import_clash_yaml(&yaml, &options).unwrap();
        profile.nodes.extend(bundle.profile.nodes.clone());
        profile.subscriptions.push(Subscription {
            provider_members: BTreeMap::new(),
            id: id.to_owned(),
            name: "旧订阅".to_owned(),
            kind: crate::config::SubscriptionKind::Clash,
            url_ref: subscription_url_ref(id),
            source_label: "https://example.com".to_owned(),
            enabled: true,
            auto_refresh: true,
            refresh_interval_hours: 6,
            updated_at_ms: 1,
            last_error: None,
            usage: None,
            unsupported_nodes: 0,
        });
        bundle.profile.nodes
    }

    #[test]
    fn userinfo_parser_extracts_quota_and_expiry() {
        let usage =
            parse_userinfo("upload=100; download=200; total=1000; expire=1900000000").unwrap();
        assert_eq!(usage.upload_bytes, 100);
        assert_eq!(usage.download_bytes, 200);
        assert_eq!(usage.total_bytes, 1000);
        assert_eq!(usage.expire_at, Some(1_900_000_000));
        assert!(parse_userinfo("").is_none());
        assert!(parse_userinfo("unknown=1").is_none());
        let partial = parse_userinfo("total=42").unwrap();
        assert_eq!(partial.total_bytes, 42);
    }

    #[test]
    fn url_validation_sanitizes_token_and_requires_http() {
        let label =
            validate_subscription_url("https://user:pass@sub.example.com:8443/api/v1?token=secret")
                .unwrap();
        assert_eq!(label, "https://sub.example.com:8443");
        assert!(!label.contains("secret"));
        assert!(validate_subscription_url("file:///etc/passwd").is_err());
        assert!(validate_subscription_url("https://example.com/\n").is_err());
        assert!(validate_subscription_url("").is_err());
    }

    #[test]
    fn plan_adds_subscription_and_keeps_user_objects() {
        let mut profile = base_profile();
        profile.rules.push(Rule {
            id: "r1".to_owned(),
            kind: RuleKind::DomainSuffix,
            value: "example.com".to_owned(),
            target: Target::Direct,
            no_resolve: false,
            enabled: true,
        });
        let yaml = payload(&[("节点 1", 1080), ("节点 2", 1081)]);
        let plan = plan_subscription_update(
            &profile,
            None,
            "我的订阅",
            &subscription_url_ref("sub_x"),
            "https://example.com",
            &yaml,
            Some(SubscriptionUsage {
                total_bytes: 100,
                ..Default::default()
            }),
        )
        .unwrap();
        assert!(!plan.summary.blocking, "{:?}", plan.blocking_issues);
        assert_eq!(plan.summary.added, 2);
        assert_eq!(plan.profile.nodes.len(), 2);
        assert_eq!(plan.profile.rules.len(), 1);
        assert_eq!(plan.profile.subscriptions.len(), 1);
        assert_eq!(
            plan.profile.subscriptions[0]
                .usage
                .as_ref()
                .unwrap()
                .total_bytes,
            100
        );
        assert_eq!(plan.pending_secrets.len(), 0);
    }

    #[test]
    fn default_split_only_applies_to_node_sources_without_imported_rules() {
        let yaml = payload(&[("A", 1081)]);
        let plan = |text: &str| {
            plan_subscription_update(
                &Profile::default(),
                None,
                "订阅",
                "sub/url",
                "https://example.com",
                text,
                None,
            )
            .unwrap()
            .profile
        };
        let direct = plan(&yaml);
        assert_eq!(direct.runtime.default_target, Target::Direct);
        assert!(!direct.runtime.smart_defaults);
        let refreshed = plan_subscription_update(
            &direct,
            Some(&direct.subscriptions[0].id),
            "订阅",
            "sub/url",
            "https://example.com",
            &payload(&[("A", 1081), ("B", 1082)]),
            None,
        )
        .unwrap()
        .profile;
        assert_eq!(refreshed.runtime.default_target, Target::Direct);
        assert!(refreshed
            .groups
            .iter()
            .all(|group| group.members.contains(&refreshed.nodes[1].id)));
        let nodes = plan(yaml.split("rules:").next().unwrap());
        assert!(nodes.runtime.smart_defaults);
        assert!(matches!(
            nodes.runtime.default_target,
            Target::Outbound { .. }
        ));
        let explicit =
            plan(&yaml.replace("MATCH,DIRECT", "DOMAIN,example.org,DIRECT\n  - MATCH,A"));
        assert!(!explicit.runtime.smart_defaults);
        let compiled = crate::compile::compile_profile(&explicit).unwrap();
        assert_eq!(compiled.config.rules.len(), explicit.rules.len());
        assert_eq!(
            explicit.runtime.default_target,
            Target::Outbound {
                id: explicit.nodes[0].id.clone()
            }
        );
    }

    #[test]
    fn first_subscription_import_adopts_rules_dns_and_refresh_keeps_them() {
        let yaml = r#"
proxies:
  - name: A
    type: socks5
    server: 127.0.0.1
    port: 1101
  - name: B
    type: socks5
    server: 127.0.0.1
    port: 1102
proxy-groups:
  - name: 节点选择
    type: select
    proxies: [自动选择, A, B]
  - name: 自动选择
    type: url-test
    proxies: [A, B]
hosts:
  cdn.example.test: 10.5.6.7
rules:
  - DOMAIN-SUFFIX,doubao.com,DIRECT
  - DOMAIN-SUFFIX,openai.com,节点选择
  - PROCESS-NAME,curl,REJECT
  - MATCH,节点选择
"#;
        let profile = Profile::default();
        let plan = plan_subscription_update(
            &profile,
            None,
            "订阅",
            "sub/url",
            "https://example.com",
            yaml,
            None,
        )
        .unwrap();
        assert!(!plan.summary.blocking, "issues: {:?}", plan.blocking_issues);
        assert_eq!(plan.summary.added, 2);
        assert_eq!(plan.profile.rules.len(), 3);
        let select_id = plan
            .profile
            .groups
            .iter()
            .find(|group| group.group_type == GroupType::Select)
            .unwrap()
            .id
            .clone();
        match &plan.profile.rules[1].target {
            Target::Group { id } => assert_eq!(id, &select_id),
            other => panic!("unexpected target {other:?}"),
        }
        assert_eq!(plan.profile.rules[2].kind, RuleKind::ProcessName);
        assert!(matches!(plan.profile.rules[2].target, Target::Reject));
        assert_eq!(
            plan.profile.dns.hosts.get("cdn.example.test"),
            Some(&vec!["10.5.6.7".to_owned()])
        );
        let sub_id = plan.summary.subscription_id.clone().unwrap();
        let mut profile = plan.profile;
        profile
            .ai_routing
            .providers
            .push(crate::config::AiProviderRoute {
                provider_id: "p".into(),
                host: "api.example.com".into(),
                target: Target::Group {
                    id: select_id.clone(),
                },
            });

        // Refresh adds C; existing groups keep their ids and
        // the imported rules/DNS stay in place.
        let yaml2 = yaml
            .replace(
                "    port: 1102
",
                "    port: 1102
  - name: C
    type: socks5
    server: 127.0.0.1
    port: 1103
",
            )
            .replace("proxies: [自动选择, A, B]", "proxies: [自动选择, A, B, C]")
            .replace("proxies: [A, B]", "proxies: [A, B, C]");
        let refresh = plan_subscription_update(
            &profile,
            Some(&sub_id),
            "订阅",
            "sub/url",
            "https://example.com",
            &yaml2,
            None,
        )
        .unwrap();
        assert!(
            !refresh.summary.blocking,
            "issues: {:?}",
            refresh.blocking_issues
        );
        assert_eq!(refresh.summary.added, 1);
        assert_eq!(refresh.profile.nodes.len(), 3);
        assert_eq!(refresh.profile.rules.len(), 3);
        assert!(refresh
            .profile
            .groups
            .iter()
            .any(|group| group.id == select_id));
        assert_eq!(refresh.profile.ai_routing, profile.ai_routing);
        assert!(refresh.profile.dns.hosts.contains_key("cdn.example.test"));
        let issue_count = refresh.profile.import_issues.len();
        let repeated = plan_subscription_update(
            &refresh.profile,
            Some(&sub_id),
            "订阅",
            "sub/url",
            "https://example.com",
            &yaml2,
            None,
        )
        .unwrap();
        assert!(!repeated.summary.blocking);
        assert_eq!(
            repeated.profile.import_issues.len(),
            issue_count,
            "repeated refresh must not duplicate importer warnings"
        );

        // Refresh removing nodes also rebuilds the managed groups while the
        // imported rules keep pointing at the replacement group ids.
        let yaml3 = yaml
            .replace(
                "  - name: B\n    type: socks5\n    server: 127.0.0.1\n    port: 1102\n",
                "",
            )
            .replace("proxies: [自动选择, A, B]", "proxies: [自动选择, A]")
            .replace("proxies: [A, B]", "proxies: [A]");
        let removal = plan_subscription_update(
            &refresh.profile,
            Some(&sub_id),
            "订阅",
            "sub/url",
            "https://example.com",
            &yaml3,
            None,
        )
        .unwrap();
        assert!(
            !removal.summary.blocking,
            "issues: {:?}",
            removal.blocking_issues
        );
        assert_eq!(removal.profile.nodes.len(), 1);
        assert_eq!(removal.summary.removed, 2);
        assert_eq!(removal.profile.rules.len(), 3);
    }

    #[test]
    fn adding_a_subscription_keeps_the_selected_local_node() {
        let mut profile = import_subscription_payload(
            &payload(&[("local", 9999)]).replace("rules:\n  - MATCH,DIRECT\n", ""),
            &ImportOptions::default(),
        )
        .unwrap()
        .profile;
        assert_eq!(profile.nodes.len(), 1);
        profile.runtime.default_target = Target::Outbound {
            id: profile.nodes[0].id.clone(),
        };
        let plan = plan_subscription_update(
            &profile,
            None,
            "饿饭云",
            "sub/url",
            "https://example.com",
            &payload(&[("A", 1081), ("B", 1082)]),
            None,
        )
        .unwrap();
        assert!(!plan.summary.blocking);
        assert_eq!(
            plan.profile.runtime.default_target,
            profile.runtime.default_target
        );
        assert_eq!(plan.profile.groups.len(), 1);
        let group = &plan.profile.groups[0];
        assert_eq!(group.name, "饿饭云");
        assert_eq!(group.members.len(), 2);
        assert!(!group.members.contains(&profile.nodes[0].id));
        let sub = &plan.profile.subscriptions[0];
        let second = plan_subscription_update(
            &plan.profile,
            None,
            "备用",
            "sub/url2",
            "https://example.org",
            &payload(&[("C", 1083), ("D", 1084)]),
            None,
        )
        .unwrap();
        assert_eq!(second.profile.groups.len(), 2);
        let refreshed = plan_subscription_update(
            &second.profile,
            Some(&sub.id),
            "饿饭云",
            "sub/url",
            "https://example.com",
            &payload(&[("B", 1082), ("E", 1085)]),
            None,
        )
        .unwrap();
        assert!(
            !refreshed.summary.blocking,
            "{:?}",
            refreshed.blocking_issues
        );
        assert_eq!(refreshed.profile.groups[1], second.profile.groups[1]);
        assert_eq!(refreshed.profile.groups[0].id, group.id);
        assert!(refreshed.profile.groups[0]
            .members
            .iter()
            .all(|id| refreshed
                .profile
                .node(id)
                .unwrap()
                .subscription_id
                .as_deref()
                == Some(&sub.id)));
    }

    #[test]
    fn simple_subscription_scales_and_preserves_explicit_provider_groups() {
        let plan = |profile: &Profile, text: &str| {
            let result = plan_subscription_update(
                profile,
                profile.subscriptions.first().map(|s| s.id.as_str()),
                "订阅",
                "sub/url",
                "https://example.com",
                text,
                None,
            )
            .unwrap();
            assert!(!result.summary.blocking, "{:?}", result.blocking_issues);
            result.profile
        };
        let one = payload(&[("A", 1081)]).replace("rules:\n  - MATCH,DIRECT\n", "");
        let single = plan(&Profile::default(), &one);
        assert!(single.groups.is_empty());
        let both = plan(
            &single,
            &payload(&[("A", 1081), ("B", 1082)]).replace("rules:\n  - MATCH,DIRECT\n", ""),
        );
        assert_eq!(both.groups.len(), 1);
        assert_eq!(both.groups[0].group_type, GroupType::UrlTest);
        let back = plan(&both, &one);
        assert!(back.groups.is_empty());
        assert_eq!(
            back.runtime.default_target,
            Target::Outbound {
                id: back.nodes[0].id.clone()
            }
        );
        let imported = plan(&Profile::default(), &format!("{one}\nproxy-groups:\n  - name: 专线\n    type: select\n    proxies: [A]\nrules:\n  - MATCH,专线\n"));
        assert_eq!(imported.groups.len(), 1);
        assert_eq!(imported.groups[0].name, "专线");
        assert_eq!(
            imported.runtime.default_target,
            Target::Group {
                id: imported.groups[0].id.clone()
            }
        );
        let replacement = payload(&[("B", 1082)]).replace("rules:\n  - MATCH,DIRECT\n", "");
        let refreshed = plan(&imported, &format!("{replacement}\nproxy-groups:\n  - name: 专线\n    type: select\n    proxies: [B]\nrules:\n  - MATCH,专线\n"));
        assert_eq!(refreshed.groups[0].id, imported.groups[0].id);
        assert_eq!(
            refreshed.groups[0].members,
            vec![refreshed.nodes[0].id.clone()]
        );
        assert_eq!(
            refreshed.runtime.default_target,
            imported.runtime.default_target
        );
    }

    #[test]
    fn new_subscription_with_unconvertible_rules_still_imports_nodes() {
        let yaml = r#"
proxies:
  - name: A
    type: socks5
    server: 127.0.0.1
    port: 1201
proxy-groups:
  - name: auto
    type: select
    proxies: [A]
rules:
  - GEOIP,US,DIRECT
  - MATCH,auto
"#;
        let plan = plan_subscription_update(
            &Profile::default(),
            None,
            "订阅",
            "sub/url",
            "https://example.com",
            yaml,
            None,
        )
        .unwrap();
        assert!(!plan.summary.blocking, "issues: {:?}", plan.blocking_issues);
        assert_eq!(plan.profile.nodes.len(), 1);
        assert!(plan.profile.rules.is_empty());
        assert!(plan
            .profile
            .import_issues
            .iter()
            .any(|issue| issue.code == "subscription_extra_sections_ignored"));
    }

    #[test]
    fn refresh_replaces_stale_importer_warnings_from_replaced_nodes() {
        let yaml1 = r#"
proxies:
  - name: stale-node
    type: anytls
    server: a.example.test
    port: 443
    password: secret
    sni: a.example.test
    skip-cert-verify: true
rules:
  - MATCH,DIRECT
"#;
        let first = plan_subscription_update(
            &Profile::default(),
            None,
            "订阅",
            "sub/url",
            "https://example.com",
            yaml1,
            None,
        )
        .unwrap();
        assert!(!first.summary.blocking, "{:?}", first.blocking_issues);
        assert!(
            first
                .profile
                .import_issues
                .iter()
                .any(|issue| issue.message.contains("stale-node")),
            "expected node warning for the first payload: {:?}",
            first.profile.import_issues
        );
        let sub_id = first.summary.subscription_id.clone().unwrap();

        let yaml2 = yaml1.replace("stale-node", "fresh-node");
        let refresh = plan_subscription_update(
            &first.profile,
            Some(&sub_id),
            "订阅",
            "sub/url",
            "https://example.com",
            &yaml2,
            None,
        )
        .unwrap();
        assert!(!refresh.summary.blocking, "{:?}", refresh.blocking_issues);
        let messages: Vec<&str> = refresh
            .profile
            .import_issues
            .iter()
            .map(|issue| issue.message.as_str())
            .collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("fresh-node")),
            "fresh node warning missing: {messages:?}"
        );
        assert!(
            !messages
                .iter()
                .any(|message| message.contains("stale-node")),
            "stale importer warning for a replaced node was kept: {messages:?}"
        );
    }

    #[test]
    fn refreshing_one_subscription_keeps_another_subscriptions_warnings() {
        let yaml_a = r#"
proxies:
  - name: a-old-node
    type: anytls
    server: a.example.test
    port: 443
    password: secret
    sni: a.example.test
    skip-cert-verify: true
rules:
  - MATCH,DIRECT
"#;
        let first = plan_subscription_update(
            &Profile::default(),
            None,
            "订阅A",
            "sub/url-a",
            "https://example.com/a",
            yaml_a,
            None,
        )
        .unwrap();
        assert!(!first.summary.blocking, "{:?}", first.blocking_issues);
        let yaml_b = r#"
proxies:
  - name: b-old-node
    type: anytls
    server: b.example.test
    port: 443
    password: secret
    sni: b.example.test
    skip-cert-verify: true
rules:
  - MATCH,DIRECT
"#;
        let second = plan_subscription_update(
            &first.profile,
            None,
            "订阅B",
            "sub/url-b",
            "https://example.com/b",
            yaml_b,
            None,
        )
        .unwrap();
        assert!(!second.summary.blocking, "{:?}", second.blocking_issues);
        let sub_b = second.summary.subscription_id.clone().unwrap();

        let yaml_b2 = yaml_b.replace("b-old-node", "b-new-node");
        let refresh = plan_subscription_update(
            &second.profile,
            Some(&sub_b),
            "订阅B",
            "sub/url-b",
            "https://example.com/b",
            &yaml_b2,
            None,
        )
        .unwrap();
        assert!(!refresh.summary.blocking, "{:?}", refresh.blocking_issues);
        let messages: Vec<&str> = refresh
            .profile
            .import_issues
            .iter()
            .map(|issue| issue.message.as_str())
            .collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("a-old-node")),
            "warnings from the untouched subscription disappeared: {messages:?}"
        );
        assert!(
            messages
                .iter()
                .any(|message| message.contains("b-new-node")),
            "fresh warning for the refreshed subscription missing: {messages:?}"
        );
        assert!(
            !messages
                .iter()
                .any(|message| message.contains("b-old-node")),
            "stale warning from the refreshed subscription was kept: {messages:?}"
        );
    }

    #[test]
    fn refresh_preserves_node_ids_and_favorites_and_removes_unused_nodes() {
        let mut profile = base_profile();
        let old_nodes = add_existing_subscription(&mut profile, "sub_a");
        profile.node_mut(&old_nodes[0].id).unwrap().favorite = true;
        // Update: node A renamed (same natural key), node B removed, node C added.
        let yaml = "proxies:\n  - name: \"旧节点 A 改名\"\n    type: socks5\n    server: 127.0.0.1\n    port: 1081\n  - name: \"新节点 C\"\n    type: socks5\n    server: 127.0.0.1\n    port: 1083\nrules:\n  - MATCH,DIRECT\n";
        let plan = plan_subscription_update(
            &profile,
            Some("sub_a"),
            "新名字",
            &subscription_url_ref("sub_a"),
            "https://example.com",
            yaml,
            None,
        )
        .unwrap();
        assert!(!plan.summary.blocking, "{:?}", plan.blocking_issues);
        assert_eq!(plan.summary.added, 1);
        assert_eq!(plan.summary.removed, 1);
        assert_eq!(plan.summary.updated, 1);
        assert_eq!(plan.profile.nodes.len(), 2);
        let kept = plan
            .profile
            .nodes
            .iter()
            .find(|node| node.label == "旧节点 A 改名")
            .unwrap();
        assert_eq!(kept.id, old_nodes[0].id);
        assert!(kept.favorite, "favourite must be preserved");
        // Subscription settings preserved across rename.
        let sub = plan.profile.subscription("sub_a").unwrap();
        assert_eq!(sub.name, "新名字");
        assert!(sub.auto_refresh);
        assert_eq!(sub.refresh_interval_hours, 6);
        assert_eq!(
            plan.removed_secret_refs.len(),
            0,
            "socks5 without credentials has no secret"
        );
    }

    #[test]
    fn refresh_refuses_to_orphan_pinned_app_policy_or_default_exit() {
        let mut profile = base_profile();
        let old_nodes = add_existing_subscription(&mut profile, "sub_b");
        let pinned_id = old_nodes[1].id.clone();
        profile.app_policies.push(AppPolicy {
            id: "app_1".to_owned(),
            identity_key: "bundle:com.example.app".to_owned(),
            label: "示例应用".to_owned(),
            mode: AppPolicyMode::Fixed,
            target: Some(Target::Outbound {
                id: pinned_id.clone(),
            }),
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
        // Node B (port 1082) disappears.
        let yaml = payload(&[("旧节点 A", 1081)]);
        let plan = plan_subscription_update(
            &profile,
            Some("sub_b"),
            "旧订阅",
            &subscription_url_ref("sub_b"),
            "https://example.com",
            &yaml,
            None,
        )
        .unwrap();
        assert!(plan.summary.blocking);
        assert!(plan
            .blocking_issues
            .iter()
            .any(|issue| issue.code == "removed_node_referenced"));
        assert_eq!(
            plan.profile.nodes.len(),
            2,
            "previous valid profile must stay untouched"
        );
        assert_eq!(
            plan.profile.app_policies[0].target,
            Some(Target::Outbound { id: pinned_id })
        );
        assert!(plan.pending_secrets.is_empty());
    }

    #[test]
    fn blocking_parse_issue_refuses_update_and_preserves_previous_nodes() {
        let mut profile = base_profile();
        add_existing_subscription(&mut profile, "sub_c");
        let bad_yaml = "proxies:\n  - name: bad\n    type: vmess\n    server: a.example.com\n    port: 443\n    uuid: 11111111-1111-1111-1111-111111111111\nrules:\n  - DOMAIN,a.example.com,bad\n  - MATCH,DIRECT\n";
        let plan = plan_subscription_update(
            &profile,
            Some("sub_c"),
            "旧订阅",
            &subscription_url_ref("sub_c"),
            "https://example.com",
            bad_yaml,
            None,
        )
        .unwrap();
        assert!(plan.summary.blocking);
        assert_eq!(plan.profile.nodes.len(), 2);
        // vmess is the only node in this payload; nodes-only subscription
        // import must refuse it instead of confirming an empty subscription.
        assert!(plan
            .blocking_issues
            .iter()
            .any(|issue| issue.code == "subscription_no_supported_nodes"));
    }

    #[test]
    fn group_and_rule_references_to_removed_node_are_blocking() {
        let mut profile = base_profile();
        let old_nodes = add_existing_subscription(&mut profile, "sub_d");
        profile.groups.push(ProxyGroup {
            id: "grp".to_owned(),
            name: "组".to_owned(),
            group_type: GroupType::Select,
            members: vec![old_nodes[1].id.clone()],
            selected: Some(old_nodes[1].id.clone()),
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
            enabled: true,
        });
        let yaml = payload(&[("旧节点 A", 1081)]);
        let plan = plan_subscription_update(
            &profile,
            Some("sub_d"),
            "旧订阅",
            &subscription_url_ref("sub_d"),
            "https://example.com",
            &yaml,
            None,
        )
        .unwrap();
        assert!(plan.summary.blocking);
        assert!(plan
            .summary
            .removed_nodes
            .iter()
            .any(|node| node.id == old_nodes[1].id));
    }
    #[test]
    fn outline_dynamic_plan_keeps_node_identity_and_rotates_secret_transactionally() {
        let empty = Profile::default();
        let bundle1 = crate::outline::analyze_payload(
            r#"{"server":"outline.example","server_port":8388,"password":"first-password","method":"chacha20-ietf-poly1305"}"#,
        )
        .unwrap();
        let plan1 = plan_outline_update(
            &empty,
            None,
            "sub_outline",
            "Outline 动态",
            "subscription/sub_outline",
            "Outline · outline.example",
            &bundle1,
        )
        .unwrap();
        assert!(!plan1.summary.blocking, "{:?}", plan1.blocking_issues);
        assert_eq!(plan1.summary.added, 1);
        assert_eq!(
            plan1.summary.subscription_id.as_deref(),
            Some("sub_outline")
        );
        let node1 = &plan1.profile.nodes[0];
        assert_eq!(node1.label, "Outline 动态");
        assert_eq!(node1.source, "outline");
        assert_eq!(node1.subscription_id.as_deref(), Some("sub_outline"));
        assert_eq!(plan1.pending_secrets.len(), 1);
        assert_eq!(
            plan1.pending_secrets[0].reference,
            node_secret_reference(&node1.id)
        );
        assert_eq!(plan1.removed_secret_refs.len(), 0);
        let subscription = plan1
            .profile
            .subscription("sub_outline")
            .expect("subscription record");
        assert_eq!(
            subscription.kind,
            crate::config::SubscriptionKind::OutlineDynamic
        );
        assert_eq!(subscription.source_label, "Outline · outline.example");
        assert!(plan1.profile.groups.is_empty());
        let node_id = node1.id.clone();
        let old_secret_ref = node1.secret_ref.clone().unwrap();
        let old_fingerprint = node1.credential_fingerprint.clone().unwrap();

        // A user pins an application to the Outline node.
        let mut bound = plan1.profile.clone();
        bound.app_policies.push(crate::config::AppPolicy {
            id: "app_outline".to_owned(),
            identity_key: "path:/usr/bin/curl".to_owned(),
            label: "curl".to_owned(),
            mode: crate::config::AppPolicyMode::Fixed,
            target: Some(Target::Outbound {
                id: node_id.clone(),
            }),
            rules: Vec::new(),
            route_after_rules: None,
            upload_limit_kbps: None,
            download_limit_kbps: None,
            max_connections: None,
            quota_bytes: None,
            quota_period: None,
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        });
        assert!(bound.blocking_issues().is_empty());

        // Password, server, port and cipher all change.
        let bundle2 = crate::outline::analyze_payload(
            r#"{"server":"outline2.example","server_port":8389,"password":"second-password","method":"aes-256-gcm"}"#,
        )
        .unwrap();
        let plan2 = plan_outline_update(
            &bound,
            Some("sub_outline"),
            "sub_outline",
            "Outline 动态",
            "subscription/sub_outline",
            "Outline · outline2.example",
            &bundle2,
        )
        .unwrap();
        assert!(!plan2.summary.blocking, "{:?}", plan2.blocking_issues);
        assert_eq!(plan2.summary.updated, 1);
        let node2 = plan2
            .profile
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .expect("node id must stay stable across credential rotation");
        assert_eq!(node2.host, "outline2.example");
        assert_eq!(node2.port, 8389);
        assert_eq!(node2.method.as_deref(), Some("aes-256-gcm"));
        assert_ne!(
            node2.credential_fingerprint.as_deref(),
            Some(old_fingerprint.as_str())
        );
        let new_secret_ref = node2.secret_ref.clone().unwrap();
        assert_ne!(new_secret_ref, old_secret_ref);
        assert_eq!(plan2.pending_secrets.len(), 1);
        assert_eq!(plan2.pending_secrets[0].reference, new_secret_ref);
        assert_eq!(plan2.pending_secrets[0].value, "second-password");
        assert_eq!(plan2.removed_secret_refs, vec![old_secret_ref.clone()]);
        assert!(matches!(
            &plan2.profile.app_policy("app_outline").unwrap().target,
            Some(Target::Outbound { id }) if *id == node_id
        ));
        assert!(plan2.profile.blocking_issues().is_empty());

        // Same config again is a no-op that keeps the current secret ref.
        let committed = plan2.profile.clone();
        let plan3 = plan_outline_update(
            &committed,
            Some("sub_outline"),
            "sub_outline",
            "Outline 动态",
            "subscription/sub_outline",
            "Outline · outline2.example",
            &bundle2,
        )
        .unwrap();
        assert_eq!(plan3.summary.unchanged, 1);
        assert_eq!(plan3.summary.updated, 0);
        assert!(plan3.pending_secrets.is_empty());
        assert!(plan3.removed_secret_refs.is_empty());
        assert_eq!(
            plan3.profile.nodes[0].secret_ref.as_deref(),
            Some(new_secret_ref.as_str())
        );
        assert_eq!(plan3.profile.nodes[0].id, node_id);
    }
}
