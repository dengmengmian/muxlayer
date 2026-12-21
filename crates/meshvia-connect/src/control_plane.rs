//! Control-plane HTTP egress policy.
//!
//! Controller traffic (registration, membership, leases, relay tickets) must
//! not silently inherit whatever proxy environment the desktop application
//! happened to be launched with. A proxy that has stopped listening used to
//! break lease renewal and therefore the whole overlay, even though the
//! controller was directly reachable.
//!
//! The policy is explicit and typed:
//!
//! - [`ControlPlaneNetworkPolicy::Direct`] always connects directly. This is
//!   the default: an unrelated `http_proxy` in the user's shell must not be
//!   able to take the control plane down.
//! - [`ControlPlaneNetworkPolicy::Environment`] is an explicit opt-in to the
//!   conventional proxy environment (`HTTP_PROXY`, `HTTPS_PROXY`,
//!   `ALL_PROXY`, `NO_PROXY`, case-insensitive).
//! - [`ControlPlaneNetworkPolicy::Explicit`] pins one HTTP(S) or SOCKS5 proxy
//!   and an optional no-proxy list.
//!
//! This policy only governs the control plane. Underlay traffic has its own
//! socket/interface policy and user application traffic never uses this
//! client.

use std::time::Duration;

use meshvia_types::{ErrorCode, MeshError};
use reqwest::{Client, NoProxy};
use serde::{Deserialize, Serialize};

/// Default per-request timeout for controller calls. Long polls set their own
/// larger timeout through the same builder at the call site.
pub const CONTROL_PLANE_TIMEOUT: Duration = Duration::from_secs(10);

/// How controller HTTP requests select their network egress.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ControlPlaneNetworkPolicy {
    /// Never consult proxy environment variables or system proxy settings.
    #[default]
    Direct,
    /// Explicitly honor the conventional proxy environment variables.
    Environment,
    /// Use exactly this proxy for controller traffic.
    Explicit {
        /// `http://`, `https://`, `socks5://` or `socks5h://` URL.
        url: String,
        /// Optional comma-separated hosts/CIDRs that bypass the proxy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no_proxy: Option<String>,
    },
}

impl ControlPlaneNetworkPolicy {
    /// Validate the policy before a client is built. Invalid configuration is
    /// a typed error, never a silent fallback to direct.
    pub fn validate(&self) -> Result<(), MeshError> {
        if let Self::Explicit { url, no_proxy } = self {
            let parsed = url::Url::parse(url).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("control-plane proxy URL is invalid: {error}"),
                )
            })?;
            let scheme = parsed.scheme();
            if !matches!(scheme, "http" | "https" | "socks5" | "socks5h") {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "control-plane proxy scheme {scheme:?} is unsupported; use http, https, socks5 or socks5h"
                    ),
                ));
            }
            if parsed.host_str().is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "control-plane proxy URL has no host",
                ));
            }
            if parsed.port_or_known_default().is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "control-plane proxy URL must include a port (no default exists for this scheme)",
                ));
            }
            if let Some(list) = no_proxy {
                if list.len() > 4096 || list.chars().any(char::is_control) {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "control-plane no-proxy list is too long or contains control characters",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Human-readable policy label for diagnostics. Never used for control
    /// flow decisions.
    pub fn label(&self) -> String {
        match self {
            Self::Direct => "direct".to_owned(),
            Self::Environment => "environment".to_owned(),
            Self::Explicit { url, .. } => format!("explicit:{url}"),
        }
    }

    /// Build the controller HTTP client for this policy.
    ///
    /// `Direct` calls `no_proxy()`, which disables reqwest's environment
    /// proxy detection entirely. `Environment` leaves the default in place.
    pub fn build_client(&self, timeout: Duration) -> Result<Client, MeshError> {
        self.build_client_with_resolver(timeout, None)
    }

    pub(crate) fn build_client_with_resolver(
        &self,
        timeout: Duration,
        resolver: Option<std::sync::Arc<crate::endpoint_resolver::EndpointResolver>>,
    ) -> Result<Client, MeshError> {
        self.validate()?;
        let builder = Client::builder().timeout(timeout);
        let builder = if let Some(resolver) = resolver {
            builder.dns_resolver(resolver)
        } else {
            builder
        };
        let builder = match self {
            Self::Direct => builder.no_proxy(),
            Self::Environment => builder,
            Self::Explicit { url, no_proxy } => {
                let proxy = reqwest::Proxy::all(url).map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        format!("control-plane proxy could not be configured: {error}"),
                    )
                })?;
                let proxy = match no_proxy {
                    Some(list) if !list.trim().is_empty() => match NoProxy::from_string(list) {
                        Some(no_proxy) => proxy.no_proxy(Some(no_proxy)),
                        None => proxy,
                    },
                    _ => proxy,
                };
                builder.proxy(proxy)
            }
        };
        builder.build().map_err(|error| {
            MeshError::with_context(
                ErrorCode::ControllerUnavailable,
                format!(
                    "controller HTTP client could not be built for policy {}: {error}",
                    self.label()
                ),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_is_direct() {
        assert_eq!(
            ControlPlaneNetworkPolicy::default(),
            ControlPlaneNetworkPolicy::Direct
        );
    }

    #[test]
    fn explicit_policy_requires_supported_scheme_and_port() {
        for url in [
            "ftp://127.0.0.1:8080",
            "socks5://127.0.0.1",
            "not a url",
            "http://:8080",
        ] {
            let policy = ControlPlaneNetworkPolicy::Explicit {
                url: url.to_owned(),
                no_proxy: None,
            };
            assert!(policy.validate().is_err(), "{url} should be rejected");
        }
        for url in [
            "http://127.0.0.1:8080",
            "https://proxy.example:443",
            "socks5://127.0.0.1:1080",
            "socks5h://127.0.0.1:1080",
        ] {
            let policy = ControlPlaneNetworkPolicy::Explicit {
                url: url.to_owned(),
                no_proxy: Some("localhost,127.0.0.0/8".to_owned()),
            };
            assert!(policy.validate().is_ok(), "{url} should be accepted");
        }
    }

    #[test]
    fn round_trips_through_json() {
        for policy in [
            ControlPlaneNetworkPolicy::Direct,
            ControlPlaneNetworkPolicy::Environment,
            ControlPlaneNetworkPolicy::Explicit {
                url: "socks5://127.0.0.1:1080".to_owned(),
                no_proxy: Some("localhost".to_owned()),
            },
        ] {
            let encoded = serde_json::to_string(&policy).unwrap();
            let decoded: ControlPlaneNetworkPolicy = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, policy);
        }
    }
}
