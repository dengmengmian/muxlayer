//! Desktop adapter for the read-only Unified Gateway inspector.
//!
//! The UI receives typed observations. This module never changes routes, DNS,
//! system proxies or third-party processes.

use meshvia_gateway::conflict::{self, ConflictContext, NetworkConflict};
use meshvia_gateway::macos::{self, SystemCommandRunner};
use meshvia_gateway::proxy::{self, ProxyProbe, ProxyTarget};
use meshvia_gateway::snapshot::{MeshObservation, NetworkSnapshot};
use meshvia_gateway::trace::{self, ConnectionTrace, TraceProxyMode, TraceRequest};
use meshvia_types::{ErrorCode, MeshError};
use serde::Serialize;

use crate::config::DesktopConfig;

#[derive(Debug, Clone, Serialize)]
pub struct NetworkInspectorView {
    pub snapshot: NetworkSnapshot,
    pub conflicts: Vec<NetworkConflict>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProxyDiscoveryView {
    pub target: String,
    pub probes: Vec<ProxyProbe>,
    pub limitations: Vec<String>,
}

pub async fn collect(config: &DesktopConfig) -> Result<NetworkInspectorView, MeshError> {
    let mesh = MeshObservation {
        underlay_interface: config.underlay_interface.clone(),
        controller_hosts: config
            .controller
            .as_ref()
            .map(|controller| controller.url.clone())
            .into_iter()
            .filter_map(|url| host_from_url(&url))
            .collect(),
        control_plane_policy: config.control_plane_proxy.label(),
    };
    let snapshot = macos::collect(&SystemCommandRunner, Some(mesh)).await?;
    let conflicts = conflict::detect(&snapshot, &ConflictContext::default()).await;
    Ok(NetworkInspectorView {
        snapshot,
        conflicts,
    })
}

pub async fn trace_connection(
    config: &DesktopConfig,
    target: &str,
    proxy_mode: &str,
) -> Result<ConnectionTrace, MeshError> {
    let view = collect(config).await?;
    let mut request = TraceRequest::parse(target, 443)?;
    request.proxy_mode = match proxy_mode {
        "direct" => TraceProxyMode::Direct,
        "environment" => TraceProxyMode::Environment,
        "system" => TraceProxyMode::System,
        other => {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("unknown trace proxy mode {other:?}"),
            ))
        }
    };
    trace::trace(&view.snapshot, &request, &SystemCommandRunner).await
}

/// Probe every loopback TCP listener with real HTTP CONNECT and SOCKS5
/// handshakes. This is explicitly user-triggered: the desktop does not scan
/// ports on a timer. The target defaults to a diagnostic hostname; the UI can
/// override it.
pub async fn discover_local_proxies(
    config: &DesktopConfig,
    target: Option<&str>,
) -> Result<ProxyDiscoveryView, MeshError> {
    let view = collect(config).await?;
    let target = target.unwrap_or("example.com:443");
    let (host, port) = match target.rsplit_once(':') {
        Some((host, port)) => {
            let port = port.parse::<u16>().map_err(|_| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "probe target port")
            })?;
            (host, port)
        }
        None => (target, 443),
    };
    let target = ProxyTarget::new(host, port)?;
    let probes = proxy::verify_local_candidates(
        &view.snapshot.proxy_listeners,
        &target,
        std::time::Duration::from_millis(1_500),
    )
    .await;
    let mut limitations = view.snapshot.limitations.clone();
    limitations.push(
        "a successful proxy handshake proves protocol/exit connectivity, not authorization or enablement"
            .to_owned(),
    );
    Ok(ProxyDiscoveryView {
        target: target.authority(),
        probes,
        limitations,
    })
}

fn host_from_url(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split('/').next()?;
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once(']').map(|(host, _)| host)?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_controller_hosts_without_credentials() {
        assert_eq!(
            host_from_url("https://controller.example:8443/p1"),
            Some("controller.example".to_owned())
        );
        assert_eq!(host_from_url("http://[::1]:8080"), Some("::1".to_owned()));
        assert_eq!(host_from_url("ftp://controller"), None);
    }
}
