//! Manual probe for the configurable per-session relay budget.
//!
//! This test is ignored by default because it measures wall-clock throughput.
//! Run it explicitly against a loopback relay:
//!
//! ```text
//! cargo test -p meshvia-relay --test rate_policy -- --ignored --nocapture
//! ```
//!
//! It proves the policy is enforced at the configured sustained rate, not just
//! that a configuration value was accepted.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use meshvia_connect::control::RelayTicketBody;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::relay::{RelayAck, RelayData, RelayRegistration};
use meshvia_connect::wire::{random_token_hex, SessionId, SignedByController, P1_WIRE_VERSION};
use meshvia_relay::{Relay, RelayPolicy};
use meshvia_types::NetworkId;
use tokio::net::UdpSocket;

const PAYLOAD: usize = 1_200;

async fn recv(socket: &UdpSocket) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; 4096];
    match tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut buffer)).await {
        Ok(Ok((length, _))) => Some(buffer[..length].to_vec()),
        _ => None,
    }
}

struct Probe {
    measured_mbps: f64,
    sent_packets: u64,
    received_packets: u64,
    rate_limited_packets: u64,
}

async fn probe(rate_bytes_per_sec: u64) -> Probe {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let policy = RelayPolicy {
        rate_bytes_per_sec,
        // A small burst makes the sustained rate dominate within the first
        // second; the default is intentionally much larger.
        rate_burst_bytes: 64 * 1024,
        rate_packets_per_sec: 1_000_000,
        rate_packet_burst: 10_000,
        max_sessions: 16,
    };
    policy.validate().unwrap();
    let relay = Relay::with_policy(controller_public, policy);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = DeviceIdentity::generate();
    let identity_b = DeviceIdentity::generate();
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let network = NetworkId::from_bytes([7; 16]);
    let ticket = |identity: &DeviceIdentity, slot: u8| {
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: network,
                session_id,
                relay_token: relay_token.clone(),
                relay_endpoint: relay_address.to_string(),
                relay_wss_url: None,
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot,
                expires_at_ms: meshvia_connect::wire::now_ms() + 60_000,
                ticket_generation: 1,
            },
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
            60_000,
            &controller_key,
        )
        .unwrap()
    };
    let socket_a = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let socket_b = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    for (socket, identity, slot) in [(&socket_a, &identity_a, 0u8), (&socket_b, &identity_b, 1u8)] {
        let registration = RelayRegistration::build(ticket(identity, slot), identity).unwrap();
        socket
            .send_to(&registration.encode().unwrap(), relay_address)
            .await
            .unwrap();
        let ack = RelayAck::decode(&recv(socket).await.expect("registration ack")).unwrap();
        assert_eq!(ack.slot, slot);
    }
    // Drain the peer-ready notice sent to the first slot.
    let _ = recv(&socket_a).await;

    let token_bytes: [u8; 32] = hex::decode(&relay_token).unwrap().try_into().unwrap();
    let payload = vec![0xABu8; PAYLOAD];
    let received = Arc::new(AtomicU64::new(0));
    let receiver = {
        let received = received.clone();
        let socket_b = socket_b;
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 4096];
            loop {
                match socket_b.recv_from(&mut buffer).await {
                    Ok((length, _)) if length == PAYLOAD => {
                        received.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        })
    };
    let sent = Arc::new(AtomicU64::new(0));
    let sender = {
        let sent = sent.clone();
        let payload = payload.clone();
        let socket_a = socket_a;
        tokio::spawn(async move {
            // Offer roughly twice the configured rate so the relay, not the
            // sender, is the limiter.
            let batch_bytes = (rate_bytes_per_sec / 100) as usize;
            let batch = (batch_bytes / PAYLOAD).max(1);
            let mut ticker = tokio::time::interval(Duration::from_millis(5));
            loop {
                ticker.tick().await;
                for _ in 0..batch {
                    let data = RelayData {
                        session_id,
                        token: token_bytes,
                        payload: payload.clone(),
                    };
                    if socket_a
                        .send_to(&data.encode().unwrap(), relay_address)
                        .await
                        .is_err()
                    {
                        return;
                    }
                    sent.fetch_add(1, Ordering::Relaxed);
                }
            }
        })
    };

    // Warm up past the initial burst, then measure a two-second window.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let received_start = received.load(Ordering::Relaxed);
    let sent_start = sent.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let received_end = received.load(Ordering::Relaxed);
    let sent_end = sent.load(Ordering::Relaxed);

    sender.abort();
    receiver.abort();
    relay_task.abort();

    let received_packets = received_end.saturating_sub(received_start);
    let sent_packets = sent_end.saturating_sub(sent_start);
    Probe {
        measured_mbps: received_packets as f64 * PAYLOAD as f64 * 8.0 / 2.0 / 1_000_000.0,
        sent_packets,
        received_packets,
        rate_limited_packets: relay.rate_limited_packets(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual timing probe; run with --ignored --nocapture"]
async fn measure_rate_policy_at_2_5_10_mb_per_sec() {
    for rate in [2_000_000u64, 5_000_000, 10_000_000] {
        let result = probe(rate).await;
        println!(
            "configured={} bytes/s ({:.1} Mbps) measured={:.2} Mbps sent={} received={} rate_limited={}",
            rate,
            rate as f64 * 8.0 / 1_000_000.0,
            result.measured_mbps,
            result.sent_packets,
            result.received_packets,
            result.rate_limited_packets
        );
        let expected_mbps = rate as f64 * 8.0 / 1_000_000.0;
        assert!(
            result.measured_mbps > expected_mbps * 0.75
                && result.measured_mbps < expected_mbps * 1.25,
            "configured {expected_mbps:.1} Mbps but forwarded {:.2} Mbps",
            result.measured_mbps
        );
        assert!(
            result.rate_limited_packets > 0,
            "the sender offered twice the budget, so the relay must have dropped something"
        );
    }
}
