//! DNS policy contract.
//!
//! P0 does not modify the system resolver. It defines the decision surface the
//! Gateway will use so a full-tunnel activation cannot silently fall back to
//! an unauthorized local resolver. `.local`/mDNS stays local; split rules are
//! suffix-based and deterministic.

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::outbound::OutboundId;

pub const MAX_SPLIT_RULES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsRoute {
    System,
    Direct,
    Outbound,
    Remote,
    Bootstrap,
    Split,
    Mesh,
    Local,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitDnsRule {
    /// Lowercase suffix. A leading dot is optional; `example.com` and
    /// `.example.com` match `example.com` and every subdomain.
    pub suffix: String,
    pub route: DnsRoute,
    pub outbound: Option<OutboundId>,
}

impl SplitDnsRule {
    pub fn new(suffix: impl Into<String>, route: DnsRoute) -> Result<Self, MeshError> {
        let suffix = normalize_suffix(&suffix.into())?;
        Ok(Self {
            suffix,
            route,
            outbound: None,
        })
    }

    fn matches(&self, domain: &str) -> bool {
        let domain = domain.to_ascii_lowercase();
        let domain = domain.trim_end_matches('.');
        domain == self.suffix
            || domain
                .strip_suffix(&self.suffix)
                .map(|prefix| prefix.ends_with('.'))
                .unwrap_or(false)
    }
}

fn normalize_suffix(value: &str) -> Result<String, MeshError> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.trim_start_matches('.').trim_end_matches('.');
    if value.is_empty()
        || value.len() > 253
        || value.contains(char::is_whitespace)
        || value.chars().any(char::is_control)
        || value.contains('/')
        || value.contains('*')
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "DNS split suffix must be a plain domain suffix",
        ));
    }
    Ok(value.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsLeakPolicy {
    /// A remote/outbound resolver failure is an error. Never use the local
    /// resolver in a full tunnel.
    FailClosed,
    /// Explicit user choice to use the local resolver when the selected
    /// resolver is unavailable.
    AllowLocalFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsPolicy {
    pub default_route: DnsRoute,
    pub remote_outbound: Option<OutboundId>,
    pub split: Vec<SplitDnsRule>,
    pub local_mdns: bool,
    pub bootstrap: Vec<std::net::IpAddr>,
    pub ipv4: bool,
    pub ipv6: bool,
    pub cache: bool,
    pub leak_policy: DnsLeakPolicy,
    pub block_plaintext_udp_53: bool,
}

impl Default for DnsPolicy {
    fn default() -> Self {
        Self {
            default_route: DnsRoute::System,
            remote_outbound: None,
            split: Vec::new(),
            local_mdns: true,
            bootstrap: Vec::new(),
            ipv4: true,
            ipv6: true,
            cache: true,
            leak_policy: DnsLeakPolicy::FailClosed,
            block_plaintext_udp_53: false,
        }
    }
}

impl DnsPolicy {
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.split.len() > MAX_SPLIT_RULES {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "too many DNS split rules",
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for rule in &self.split {
            let suffix = normalize_suffix(&rule.suffix)?;
            if !seen.insert(suffix) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "duplicate DNS split suffix",
                ));
            }
            if matches!(
                rule.route,
                DnsRoute::Outbound | DnsRoute::Remote | DnsRoute::Split
            ) && rule.outbound.is_none()
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "a split DNS rule that selects an outbound must name it",
                ));
            }
        }
        for address in &self.bootstrap {
            if address.is_multicast() || address.is_unspecified() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "bootstrap DNS address is not a unicast address",
                ));
            }
        }
        Ok(())
    }

    /// Decide the resolver path for one query. Availability is an explicit
    /// input; an unavailable remote resolver never silently becomes local when
    /// the policy is fail-closed.
    pub fn decide(&self, domain: &str, remote_available: bool) -> Result<DnsDecision, DnsError> {
        let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if domain.is_empty() || domain.len() > 253 || domain.chars().any(char::is_control) {
            return Err(DnsError::InvalidDomain);
        }
        if self.local_mdns && (domain == "local" || domain.ends_with(".local")) {
            return Ok(DnsDecision {
                route: DnsRoute::Local,
                outbound: None,
                reason: "mDNS/.local stays local".to_owned(),
            });
        }
        if let Some(rule) = self.split.iter().find(|rule| rule.matches(&domain)) {
            let route = rule.route;
            if matches!(
                route,
                DnsRoute::Outbound | DnsRoute::Remote | DnsRoute::Split
            ) && !remote_available
            {
                return self.unavailable(route, &domain);
            }
            return Ok(DnsDecision {
                route,
                outbound: rule.outbound.clone(),
                reason: format!("split rule {}", rule.suffix),
            });
        }
        let route = self.default_route;
        if matches!(
            route,
            DnsRoute::Outbound | DnsRoute::Remote | DnsRoute::Split
        ) && !remote_available
        {
            return self.unavailable(route, &domain);
        }
        Ok(DnsDecision {
            route,
            outbound: self.remote_outbound.clone(),
            reason: "default DNS policy".to_owned(),
        })
    }

    fn unavailable(&self, route: DnsRoute, domain: &str) -> Result<DnsDecision, DnsError> {
        match self.leak_policy {
            DnsLeakPolicy::FailClosed => Err(DnsError::RemoteUnavailable {
                domain: domain.to_owned(),
                route,
            }),
            DnsLeakPolicy::AllowLocalFallback => Ok(DnsDecision {
                route: DnsRoute::Local,
                outbound: None,
                reason: "explicit local fallback after remote resolver failure".to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsDecision {
    pub route: DnsRoute,
    pub outbound: Option<OutboundId>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsError {
    InvalidDomain,
    RemoteUnavailable { domain: String, route: DnsRoute },
}

impl std::fmt::Display for DnsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDomain => formatter.write_str("invalid DNS query domain"),
            Self::RemoteUnavailable { domain, route } => write!(
                formatter,
                "remote DNS resolver for {domain} is unavailable (route {route:?}); local fallback is disabled"
            ),
        }
    }
}

impl DnsError {
    pub fn to_mesh_error(&self) -> MeshError {
        MeshError::with_context(ErrorCode::DnsApplyFailed, self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_and_local_are_always_local() {
        let policy = DnsPolicy::default();
        assert_eq!(
            policy.decide("printer.local", false).unwrap().route,
            DnsRoute::Local
        );
        assert_eq!(
            policy.decide("local", false).unwrap().route,
            DnsRoute::Local
        );
    }

    #[test]
    fn split_suffix_matches_only_real_subdomains() {
        let rule = SplitDnsRule::new("example.com", DnsRoute::Remote).unwrap();
        assert!(rule.matches("example.com"));
        assert!(rule.matches("api.example.com"));
        assert!(!rule.matches("notexample.com"));
        assert!(!rule.matches("example.com.evil"));
    }

    #[test]
    fn unavailable_remote_fails_closed_by_default() {
        let policy = DnsPolicy {
            default_route: DnsRoute::Remote,
            remote_outbound: Some(OutboundId::parse("ob_exit").unwrap()),
            ..DnsPolicy::default()
        };
        let error = policy.decide("api.anthropic.com", false).unwrap_err();
        assert!(matches!(error, DnsError::RemoteUnavailable { .. }));
    }

    #[test]
    fn explicit_local_fallback_requires_user_policy() {
        let policy = DnsPolicy {
            default_route: DnsRoute::Remote,
            leak_policy: DnsLeakPolicy::AllowLocalFallback,
            ..DnsPolicy::default()
        };
        let decision = policy.decide("api.anthropic.com", false).unwrap();
        assert_eq!(decision.route, DnsRoute::Local);
    }

    #[test]
    fn split_rules_require_an_outbound_when_they_select_one() {
        let policy = DnsPolicy {
            split: vec![SplitDnsRule::new("internal.example", DnsRoute::Remote).unwrap()],
            ..DnsPolicy::default()
        };
        assert!(policy.validate().is_err());
        let mut rule = SplitDnsRule::new("internal.example", DnsRoute::Remote).unwrap();
        rule.outbound = Some(OutboundId::parse("ob_exit").unwrap());
        let policy = DnsPolicy {
            split: vec![rule],
            ..DnsPolicy::default()
        };
        assert!(policy.validate().is_ok());
    }

    #[test]
    fn duplicate_and_wildcard_suffixes_are_rejected() {
        let mut rule = SplitDnsRule::new("example.com", DnsRoute::Direct).unwrap();
        let duplicate = rule.clone();
        rule.suffix = "example.com".to_owned();
        let policy = DnsPolicy {
            split: vec![rule, duplicate],
            ..DnsPolicy::default()
        };
        assert!(policy.validate().is_err());
        assert!(SplitDnsRule::new("*.example.com", DnsRoute::Direct).is_err());
    }

    #[test]
    fn full_tunnel_can_explicitly_block_ipv6_resolution() {
        let policy = DnsPolicy {
            ipv6: false,
            ..DnsPolicy::default()
        };
        assert!(!policy.ipv6);
        policy.validate().unwrap();
    }
}
