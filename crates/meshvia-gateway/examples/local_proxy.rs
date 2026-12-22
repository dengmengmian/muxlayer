//! Local Mixed HTTP/SOCKS5 proxy ingress.
//!
//! P0 example:
//!   cargo run -p meshvia-gateway --example local_proxy -- \
//!     --listen 127.0.0.1:1080 --outbound direct
//!
//! Native upstream:
//!   ... --outbound http --proxy 127.0.0.1:7898
//!   ... --outbound socks5 --proxy 127.0.0.1:7898
//!
//! The listener is loopback-only. The outbound is chosen explicitly; there is
//! no fallback to direct when the proxy fails.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use meshvia_gateway::inbound::{DirectOutbound, InboundLimits, InboundServer, NativeProxyOutbound};
use meshvia_gateway::outbound::OutboundId;
use meshvia_gateway::proxy::{NativeProxyConfig, ProxyProtocol};
use meshvia_gateway::snapshot::ProxyEndpoint;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut listen: SocketAddr = "127.0.0.1:1080".parse().unwrap();
    let mut outbound = "direct".to_owned();
    let mut proxy = None;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--listen" => {
                listen = arguments[index + 1]
                    .parse()
                    .expect("--listen must be ADDR:PORT");
                index += 1;
            }
            "--outbound" => {
                outbound = arguments[index + 1].clone();
                index += 1;
            }
            "--proxy" => {
                proxy = Some(arguments[index + 1].clone());
                index += 1;
            }
            other => {
                eprintln!("unknown argument {other:?}");
                std::process::exit(2);
            }
        }
        index += 1;
    }

    let id = OutboundId::parse("ob_local_ingress").unwrap();
    let outbound: Arc<dyn meshvia_gateway::inbound::InboundOutbound> = match outbound.as_str() {
        "direct" => Arc::new(DirectOutbound::new(id)),
        "http" | "socks5" => {
            let Some(proxy) = proxy else {
                eprintln!("--proxy HOST:PORT is required for a native upstream");
                std::process::exit(2);
            };
            let (host, port) = proxy.rsplit_once(':').expect("--proxy HOST:PORT");
            let config = NativeProxyConfig {
                protocol: if outbound == "http" {
                    ProxyProtocol::HttpConnect
                } else {
                    ProxyProtocol::Socks5
                },
                endpoint: ProxyEndpoint {
                    host: host.to_owned(),
                    port: port.parse().expect("--proxy port"),
                },
                secret_reference: None,
                server_name: None,
                tls_insecure: false,
            };
            Arc::new(
                NativeProxyOutbound::new(id, config, Duration::from_secs(10))
                    .expect("native proxy configuration"),
            )
        }
        other => {
            eprintln!("--outbound must be direct, http or socks5 (got {other:?})");
            std::process::exit(2);
        }
    };

    let server = InboundServer::bind(listen, outbound, InboundLimits::default())
        .await
        .expect("bind loopback ingress");
    let address = server.local_addr().expect("local address");
    let counters = server.counters();
    println!("listening on {address} (HTTP CONNECT + SOCKS5, loopback only)");
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    let status = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            println!(
                "{}",
                serde_json::to_string(&counters.snapshot(address)).unwrap()
            );
        }
    });
    server.run(cancel).await.expect("ingress run");
    status.abort();
}
