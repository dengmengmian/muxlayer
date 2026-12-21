//! Read-only macOS network inspection and optional real connection traces.
//!
//! Usage:
//!   cargo run -p meshvia-gateway --example inspect
//!   cargo run -p meshvia-gateway --example inspect -- --trace api.anthropic.com:443
//!   cargo run -p meshvia-gateway --example inspect -- --probe-local example.com:443
//!
//! All output comes from real system observations and real TCP handshakes.
//! The example never changes routes, DNS, proxies or third-party processes.

use std::time::Duration;

use meshvia_gateway::conflict::{self, ConflictContext};
use meshvia_gateway::macos::{self, SystemCommandRunner};
use meshvia_gateway::proxy::{self, ProxyTarget};
use meshvia_gateway::snapshot::MeshObservation;
use meshvia_gateway::trace::{self, TraceProxyMode, TraceRequest};
use serde_json::json;

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut traces = Vec::new();
    let mut probe_target = None;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--trace" => {
                if let Some(value) = arguments.get(index + 1) {
                    traces.push(value.clone());
                    index += 1;
                }
            }
            "--probe-local" => {
                if let Some(value) = arguments.get(index + 1) {
                    probe_target = Some(value.clone());
                    index += 1;
                }
            }
            other => {
                eprintln!("unknown argument {other:?}");
                std::process::exit(2);
            }
        }
        index += 1;
    }

    let mesh = MeshObservation {
        underlay_interface: std::env::var("MESHVIA_MESH_UNDERLAY").ok(),
        controller_hosts: std::env::var("MESHVIA_CONTROLLER_HOST")
            .ok()
            .into_iter()
            .collect(),
        control_plane_policy: std::env::var("MESHVIA_CONTROL_PLANE_POLICY")
            .unwrap_or_else(|_| "direct".to_owned()),
    };
    let runner = SystemCommandRunner;
    let snapshot = match macos::collect(&runner, Some(mesh)).await {
        Ok(snapshot) => snapshot,
        Err(error) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": false,
                    "error": error,
                }))
                .unwrap()
            );
            std::process::exit(1);
        }
    };
    let context = ConflictContext {
        mesh_owned_interfaces: std::env::var("MESHVIA_OWN_INTERFACES")
            .map(|value| value.split(',').map(str::trim).map(str::to_owned).collect())
            .unwrap_or_default(),
        gateway_inbound_ports: std::env::var("MESHVIA_GATEWAY_PORTS")
            .map(|value| {
                value
                    .split(',')
                    .filter_map(|port| port.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default(),
    };
    let conflicts = conflict::detect(&snapshot, &context).await;

    let mut trace_results = Vec::new();
    for target in traces {
        let request = match TraceRequest::parse(&target, 443) {
            Ok(mut request) => {
                request.proxy_mode = TraceProxyMode::Direct;
                request
            }
            Err(error) => {
                trace_results.push(json!({"target": target, "error": error}));
                continue;
            }
        };
        trace_results.push(json!(trace::trace(&snapshot, &request, &runner).await));
    }

    let mut probes = Vec::new();
    if let Some(target) = probe_target {
        let target = match target.rsplit_once(':') {
            Some((host, port)) => port
                .parse::<u16>()
                .ok()
                .and_then(|port| ProxyTarget::new(host, port).ok()),
            None => None,
        };
        if let Some(target) = target {
            probes = proxy::verify_local_candidates(
                &snapshot.proxy_listeners,
                &target,
                Duration::from_millis(1_500),
            )
            .await
            .into_iter()
            .map(|probe| json!(probe))
            .collect();
        }
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "snapshot": snapshot,
            "conflicts": conflicts,
            "traces": trace_results,
            "proxy_probes": probes,
        }))
        .unwrap()
    );
}
