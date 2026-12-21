use std::net::SocketAddr;
use std::sync::Arc;

use meshvia_relay::RelayPolicy;

fn parse_u64(value: &str, flag: &str) -> u64 {
    match value.parse() {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{flag} must be a number: {error}");
            std::process::exit(2);
        }
    }
}

fn parse_usize(value: &str, flag: &str) -> usize {
    match value.parse() {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{flag} must be a number: {error}");
            std::process::exit(2);
        }
    }
}

#[tokio::main]
async fn main() {
    let mut listen = "0.0.0.0:9533".to_owned();
    let mut health = "127.0.0.1:9534".to_owned();
    let mut ws_listen: Option<String> = None;
    let mut wss_listen: Option<String> = None;
    let mut tls_cert: Option<String> = None;
    let mut tls_key: Option<String> = None;
    let mut controller_public = None;
    let mut policy = RelayPolicy::default();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--listen" => listen = arguments.next().expect("--listen requires a value"),
            "--health" => health = arguments.next().expect("--health requires a value"),
            "--ws-listen" => {
                ws_listen = Some(arguments.next().expect("--ws-listen requires a value"))
            }
            "--wss-listen" => {
                wss_listen = Some(arguments.next().expect("--wss-listen requires a value"))
            }
            "--tls-cert" => tls_cert = Some(arguments.next().expect("--tls-cert requires a value")),
            "--tls-key" => tls_key = Some(arguments.next().expect("--tls-key requires a value")),
            "--controller-pubkey" => {
                controller_public = Some(
                    arguments
                        .next()
                        .expect("--controller-pubkey requires a value"),
                )
            }
            "--rate-bytes-per-sec" => {
                policy.rate_bytes_per_sec = parse_u64(
                    &arguments
                        .next()
                        .expect("--rate-bytes-per-sec requires a value"),
                    "--rate-bytes-per-sec",
                )
            }
            "--rate-burst-bytes" => {
                policy.rate_burst_bytes = parse_u64(
                    &arguments
                        .next()
                        .expect("--rate-burst-bytes requires a value"),
                    "--rate-burst-bytes",
                )
            }
            "--rate-packets-per-sec" => {
                policy.rate_packets_per_sec = parse_u64(
                    &arguments
                        .next()
                        .expect("--rate-packets-per-sec requires a value"),
                    "--rate-packets-per-sec",
                )
            }
            "--rate-packet-burst" => {
                policy.rate_packet_burst = parse_u64(
                    &arguments
                        .next()
                        .expect("--rate-packet-burst requires a value"),
                    "--rate-packet-burst",
                )
            }
            "--max-sessions" => {
                policy.max_sessions = parse_usize(
                    &arguments.next().expect("--max-sessions requires a value"),
                    "--max-sessions",
                )
            }
            other => {
                eprintln!("unknown argument {other:?}");
                std::process::exit(2);
            }
        }
    }
    let controller_public = match controller_public {
        Some(value) => match meshvia_relay::parse_public_key(&value) {
            Ok(key) => key,
            Err(error) => {
                eprintln!("invalid controller public key: {error}");
                std::process::exit(2);
            }
        },
        None => {
            eprintln!("--controller-pubkey is required");
            std::process::exit(2);
        }
    };
    if ws_listen.is_some() && wss_listen.is_some() {
        eprintln!("--ws-listen and --wss-listen are mutually exclusive");
        std::process::exit(2);
    }
    if let Err(error) = policy.validate() {
        eprintln!("invalid relay policy: {error}");
        std::process::exit(2);
    }
    if wss_listen.is_some() && (tls_cert.is_none() || tls_key.is_none()) {
        eprintln!("--wss-listen requires --tls-cert and --tls-key");
        std::process::exit(2);
    }
    if wss_listen.is_none() && (tls_cert.is_some() || tls_key.is_some()) {
        eprintln!("--tls-cert/--tls-key require --wss-listen");
        std::process::exit(2);
    }
    if let Some(address) = &ws_listen {
        match address.parse::<SocketAddr>() {
            Ok(parsed) if parsed.ip().is_loopback() => {}
            Ok(_) => {
                eprintln!(
                    "--ws-listen is plaintext and may only bind a loopback address; use --wss-listen for a public TLS endpoint"
                );
                std::process::exit(2);
            }
            Err(error) => {
                eprintln!("invalid --ws-listen address: {error}");
                std::process::exit(2);
            }
        }
    }

    let socket = match tokio::net::UdpSocket::bind(&listen).await {
        Ok(socket) => Arc::new(socket),
        Err(error) => {
            eprintln!("binding {listen} failed: {error}");
            std::process::exit(1);
        }
    };
    let relay = meshvia_relay::Relay::with_policy(controller_public, policy);
    println!("relay_listen={listen}");
    println!("relay_healthy={health}");
    println!(
        "relay_rate_bytes_per_sec={} relay_rate_burst_bytes={} relay_rate_packets_per_sec={} relay_rate_packet_burst={} relay_max_sessions={}",
        policy.rate_bytes_per_sec,
        policy.rate_burst_bytes,
        policy.rate_packets_per_sec,
        policy.rate_packet_burst,
        policy.max_sessions
    );
    if let Some(address) = &ws_listen {
        println!("relay_ws_listen={address}");
    }
    if let Some(address) = &wss_listen {
        println!("relay_wss_listen={address}");
    }
    let health_relay = relay.clone();
    tokio::spawn(async move {
        match tokio::net::TcpListener::bind(&health).await {
            Ok(listener) => {
                if let Err(error) = axum::serve(listener, health_relay.health_router()).await {
                    eprintln!("relay health server failed: {error}");
                }
            }
            Err(error) => eprintln!("binding relay health {health} failed: {error}"),
        }
    });
    if let Some(address) = ws_listen {
        let ws_relay = relay.clone();
        tokio::spawn(async move {
            match tokio::net::TcpListener::bind(&address).await {
                Ok(listener) => ws_relay.serve_ws(listener).await,
                Err(error) => eprintln!("binding relay ws {address} failed: {error}"),
            }
        });
    }
    if let Some(address) = wss_listen {
        let certificate = tls_cert.expect("validated --tls-cert");
        let key = tls_key.expect("validated --tls-key");
        let tls = match meshvia_relay::server_tls_config(
            std::path::Path::new(&certificate),
            std::path::Path::new(&key),
        ) {
            Ok(tls) => tls,
            Err(error) => {
                eprintln!("loading relay TLS identity failed: {error}");
                std::process::exit(1);
            }
        };
        let wss_relay = relay.clone();
        tokio::spawn(async move {
            match tokio::net::TcpListener::bind(&address).await {
                Ok(listener) => wss_relay.serve_wss(listener, tls).await,
                Err(error) => eprintln!("binding relay wss {address} failed: {error}"),
            }
        });
    }
    relay.serve_udp(socket).await;
}
