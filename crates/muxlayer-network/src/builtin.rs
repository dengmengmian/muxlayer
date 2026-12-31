//! Embedded routing datasets for smart splitting (国内直连 / 国外代理).
//!
//! The lists are plain text files under `data/` with provenance and license
//! notes in `data/README.md`. They are only compiled into the gateway rule
//! sets when referenced, so custom profiles pay no rule-matching cost for
//! unused entries beyond one-time parsing.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use meshvia_gateway::policy::{
    GatewayRuleConfig, GatewayRuleKind, GatewayRuleSetConfig, GatewayRuleSetKind, RuleTarget,
};

pub const BUILTIN_CN_DOMAINS: &str = "builtin_cn_domains";
pub const BUILTIN_CN_CIDR: &str = "builtin_cn_cidr";
pub const BUILTIN_PRIVATE_CIDR: &str = "builtin_private_cidr";

const CN_DOMAINS_RAW: &str = include_str!("../data/cn_domains.txt");
const CN_CIDRS_RAW: &str = include_str!("../data/cn_cidrs.txt");

const PRIVATE_CIDRS: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "::1/128",
    "::ffff:127.0.0.0/104",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

pub fn is_builtin_rule_set(id: &str) -> bool {
    matches!(
        id,
        BUILTIN_CN_DOMAINS | BUILTIN_CN_CIDR | BUILTIN_PRIVATE_CIDR
    )
}

fn valid_domain_entry(entry: &str) -> bool {
    !entry.is_empty()
        && entry.len() <= 253
        && entry.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

pub fn cn_domains() -> &'static Vec<String> {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut domains = BTreeSet::new();
        for line in CN_DOMAINS_RAW.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let value = line
                .strip_prefix("suffix:")
                .or_else(|| line.strip_prefix("full:"))
                .unwrap_or(line)
                .trim()
                .to_ascii_lowercase();
            // Rule-set matching is suffix based; exact entries are included as
            // suffixes (slightly broader, documented in data/README.md).
            if valid_domain_entry(&value) {
                domains.insert(value);
            }
        }
        domains.into_iter().collect()
    })
}

pub fn cn_cidrs() -> &'static Vec<String> {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut cidrs = BTreeSet::new();
        for line in CN_CIDRS_RAW.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.parse::<IpnetLite>().is_ok() {
                cidrs.insert(line.to_owned());
            }
        }
        cidrs.into_iter().collect()
    })
}

/// Minimal syntax check for `A.B.C.D/len` and `v6/len` without adding a
/// dependency; the gateway performs the authoritative parse later.
struct IpnetLite;

impl std::str::FromStr for IpnetLite {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (addr, prefix) = value.split_once('/').ok_or(())?;
        let prefix: u8 = prefix.parse().map_err(|_| ())?;
        if addr.parse::<std::net::Ipv4Addr>().is_ok() {
            return (prefix <= 32).then_some(Self).ok_or(());
        }
        if addr.parse::<std::net::Ipv6Addr>().is_ok() {
            return (prefix <= 128).then_some(Self).ok_or(());
        }
        Err(())
    }
}

pub fn private_cidrs() -> Vec<String> {
    PRIVATE_CIDRS
        .iter()
        .map(|item| (*item).to_owned())
        .collect()
}

/// Rule sets injected into the gateway config whenever a rule or application
/// policy references them. They are never persisted into the user profile.
pub fn gateway_rule_sets() -> Vec<GatewayRuleSetConfig> {
    let all: std::collections::BTreeSet<String> =
        [BUILTIN_CN_DOMAINS, BUILTIN_CN_CIDR, BUILTIN_PRIVATE_CIDR]
            .into_iter()
            .map(str::to_owned)
            .collect();
    gateway_rule_sets_for(&all)
}

/// Build only the referenced built-in sets so profiles that never use smart
/// splitting pay no compilation or matching cost.
pub fn gateway_rule_sets_for(
    needed: &std::collections::BTreeSet<String>,
) -> Vec<GatewayRuleSetConfig> {
    let mut out = Vec::new();
    if needed.contains(BUILTIN_CN_DOMAINS) {
        out.push(GatewayRuleSetConfig {
            id: BUILTIN_CN_DOMAINS.to_owned(),
            kind: GatewayRuleSetKind::Domain,
            entries: cn_domains().clone(),
        });
    }
    if needed.contains(BUILTIN_CN_CIDR) {
        out.push(GatewayRuleSetConfig {
            id: BUILTIN_CN_CIDR.to_owned(),
            kind: GatewayRuleSetKind::IpCidr,
            entries: cn_cidrs().clone(),
        });
    }
    if needed.contains(BUILTIN_PRIVATE_CIDR) {
        out.push(GatewayRuleSetConfig {
            id: BUILTIN_PRIVATE_CIDR.to_owned(),
            kind: GatewayRuleSetKind::IpCidr,
            entries: private_cidrs(),
        });
    }
    out
}

fn localhost_rule() -> GatewayRuleConfig {
    GatewayRuleConfig {
        id: "smart_localhost".into(),
        kind: GatewayRuleKind::Domain,
        value: "localhost".into(),
        target: RuleTarget::Direct,
        no_resolve: false,
    }
}

pub(crate) fn loopback_rules() -> Vec<GatewayRuleConfig> {
    let mut rules = vec![localhost_rule()];
    for (id, value) in [
        ("loopback_v4", "127.0.0.0/8"),
        ("loopback_v6", "::1/128"),
        ("loopback_mapped", "::ffff:127.0.0.0/104"),
    ] {
        rules.push(GatewayRuleConfig {
            id: id.into(),
            kind: GatewayRuleKind::IpCidr,
            value: value.into(),
            target: RuleTarget::Direct,
            no_resolve: true,
        });
    }
    rules
}

/// 国内地址直连规则：命中局域网、国内域名或国内 IP 时直连，其余按全局策略处理。
pub fn smart_direct_rules() -> Vec<GatewayRuleConfig> {
    vec![
        localhost_rule(),
        GatewayRuleConfig {
            id: "smart_private".to_owned(),
            kind: GatewayRuleKind::RuleSet,
            value: BUILTIN_PRIVATE_CIDR.to_owned(),
            target: RuleTarget::Direct,
            // IP literal targets still match; hostname targets avoid local
            // DNS resolution so proxied domains resolve at the remote node.
            no_resolve: true,
        },
        GatewayRuleConfig {
            id: "smart_cn_domains".to_owned(),
            kind: GatewayRuleKind::RuleSet,
            value: BUILTIN_CN_DOMAINS.to_owned(),
            target: RuleTarget::Direct,
            no_resolve: false,
        },
        GatewayRuleConfig {
            id: "smart_cn_cidr".to_owned(),
            kind: GatewayRuleKind::RuleSet,
            value: BUILTIN_CN_CIDR.to_owned(),
            target: RuleTarget::Direct,
            no_resolve: true,
        },
    ]
}

/// Built-in rule sets shown read-only in the rules UI.
pub fn summary() -> Vec<(&'static str, &'static str, &'static str, usize)> {
    vec![
        (BUILTIN_CN_DOMAINS, "国内域名", "domain", cn_domains().len()),
        (BUILTIN_CN_CIDR, "国内 IP", "ip_cidr", cn_cidrs().len()),
        (
            BUILTIN_PRIVATE_CIDR,
            "局域网 / 本机",
            "ip_cidr",
            PRIVATE_CIDRS.len(),
        ),
    ]
}
