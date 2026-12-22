//! Opt-in live Outline/Shadowsocks checks against a real access key.
//!
//! Put the access key in a local 0600 file and set `MUX_OUTLINE_KEY_FILE` to
//! its path, then run with `--ignored`. The key is never committed or logged.

use std::time::Duration;

use meshvia_gateway::access_key;
use meshvia_gateway::proxy::{ProxyHandshake, ProxyTarget};
use meshvia_gateway::shadowsocks::ShadowsocksClient;
use meshvia_gateway::snapshot::ProxyEndpoint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn live_key() -> access_key::OutlineAccessKey {
    let path = std::env::var("MUX_OUTLINE_KEY_FILE")
        .expect("MUX_OUTLINE_KEY_FILE is required for live Outline checks");
    let raw = std::fs::read_to_string(&path).expect("read local access key file");
    access_key::parse(raw.trim()).expect("access key must parse")
}

#[tokio::test]
#[ignore = "requires MUX_OUTLINE_KEY_FILE pointing at a real Outline Access Key"]
async fn live_outline_static_key_probe_and_http_round_trip() {
    let key = live_key();
    let endpoint: ProxyEndpoint = key.endpoint();
    let client = ShadowsocksClient::new(
        &endpoint,
        &key.method,
        key.password(),
        Duration::from_secs(12),
    )
    .expect("native Shadowsocks client must accept the key");
    let target = ProxyTarget::new("example.com", 80).unwrap();
    let probe = client.probe(&target, Duration::from_secs(15)).await;
    eprintln!(
        "probe handshake={:?} tcp_reachable={} tcp_connect={} latency_ms={:?} detail={}",
        probe.handshake,
        probe.tcp_reachable,
        probe.tcp_connect_supported,
        probe.latency_ms,
        probe.detail
    );
    assert_eq!(probe.handshake, ProxyHandshake::Available);
    assert!(probe.tcp_connect_supported);

    let mut stream = client
        .connect_stream(&target)
        .await
        .expect("open stream through Outline");
    stream
        .write_all(
            b"GET / HTTP/1.0\r\nHost: example.com\r\nUser-Agent: MuxLayer-R8-Live-Probe\r\n\r\n",
        )
        .await
        .unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(12), stream.read_to_end(&mut response))
        .await
        .expect("response timeout")
        .unwrap();
    let text = String::from_utf8_lossy(&response);
    eprintln!(
        "http bytes={} status_line={}",
        response.len(),
        text.lines().next().unwrap_or("")
    );
    assert!(text.starts_with("HTTP/1.0 200") || text.starts_with("HTTP/1.1 200"));
    assert!(text.contains("Example Domain"));
}

#[tokio::test]
#[ignore = "requires MUX_OUTLINE_KEY_FILE pointing at a real Outline Access Key"]
async fn live_outline_wrong_password_is_rejected() {
    let key = live_key();
    let endpoint: ProxyEndpoint = key.endpoint();
    let client = ShadowsocksClient::new(
        &endpoint,
        &key.method,
        "definitely-wrong-password",
        Duration::from_secs(4),
    )
    .expect("client construction does not verify password");
    let target = ProxyTarget::new("example.com", 80).unwrap();
    let probe = client.probe(&target, Duration::from_secs(6)).await;
    eprintln!(
        "wrong password handshake={:?} tcp_reachable={} detail={}",
        probe.handshake, probe.tcp_reachable, probe.detail
    );
    assert_ne!(probe.handshake, ProxyHandshake::Available);
    assert!(!probe.tcp_connect_supported);
}

fn dns_query() -> Vec<u8> {
    // Standard recursive A query for example.com (id 0x4d55).
    vec![
        0x4d, 0x55, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x',
        b'a', b'm', b'p', b'l', b'e', 0x03, b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01,
    ]
}

#[tokio::test]
#[ignore = "requires MUX_OUTLINE_KEY_FILE pointing at a real Outline Access Key"]
async fn live_outline_udp_dns_round_trip() {
    let key = live_key();
    let endpoint: ProxyEndpoint = key.endpoint();
    let client: ShadowsocksClient = ShadowsocksClient::new(
        &endpoint,
        &key.method,
        key.password(),
        Duration::from_secs(8),
    )
    .expect("client must build");
    let udp = client.udp_client().await.expect("open UDP association");
    let target = ProxyTarget::new("1.1.1.1", 53).unwrap();
    udp.send_to(&target, &dns_query())
        .await
        .expect("send DNS query");
    let mut buffer = vec![0u8; 2048];
    let received = tokio::time::timeout(Duration::from_secs(8), udp.recv_from(&mut buffer)).await;
    match received {
        Ok(Ok((read, source))) => {
            eprintln!(
                "udp response bytes={} source={}:{} answers={}",
                read,
                source.host,
                source.port,
                u16::from_be_bytes([buffer[6], buffer[7]])
            );
            assert!(read >= 12);
            assert_eq!(buffer[0], 0x4d);
            assert_eq!(buffer[1], 0x55);
            assert!(u16::from_be_bytes([buffer[6], buffer[7]]) > 0);
        }
        Ok(Err(error)) => panic!("UDP round trip failed: {}", error.code.name()),
        Err(_) => panic!("UDP round trip timed out"),
    }
}
