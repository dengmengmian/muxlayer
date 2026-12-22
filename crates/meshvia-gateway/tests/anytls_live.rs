//! Opt-in live AnyTLS checks against a real node.
//!
//! Set `MUX_ANYTLS_TEST_URL=anytls://PASSWORD@HOST:PORT?sni=SNI&insecure=1`
//! locally and run with `--ignored`. The URL is never committed or logged.

use std::time::Duration;

use meshvia_gateway::anytls;
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::snapshot::ProxyEndpoint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct LiveTarget {
    endpoint: ProxyEndpoint,
    password: String,
    sni: String,
    insecure: bool,
    raw: String,
}

fn live_target() -> LiveTarget {
    let raw = std::env::var("MUX_ANYTLS_TEST_URL")
        .expect("MUX_ANYTLS_TEST_URL is required for live AnyTLS checks");
    let rest = raw
        .strip_prefix("anytls://")
        .expect("URL must start with anytls://");
    let (password, rest) = rest.split_once('@').expect("URL must contain password@");
    let (hostport, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, port) = hostport
        .rsplit_once(':')
        .expect("URL must contain HOST:PORT");
    let mut sni = host.to_owned();
    let mut insecure = false;
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            if key == "sni" && !value.is_empty() {
                sni = value.to_owned();
            }
            if key == "insecure" && (value == "1" || value == "true") {
                insecure = true;
            }
        }
    }
    LiveTarget {
        endpoint: ProxyEndpoint {
            host: host.to_owned(),
            port: port.parse().expect("valid port"),
        },
        password: password.to_owned(),
        sni,
        insecure,
        raw: raw.clone(),
    }
}

#[tokio::test]
#[ignore = "requires MUX_ANYTLS_TEST_URL pointing at a real AnyTLS node"]
async fn live_anytls_probe_echoes_and_https_round_trip() {
    let live = live_target();
    let target = ProxyTarget::new("example.com", 80).unwrap();
    let probe = anytls::probe(
        &live.endpoint,
        Some(&live.sni),
        live.insecure,
        &live.password,
        &target,
        Duration::from_secs(15),
    )
    .await;
    assert!(
        probe.is_available(),
        "live AnyTLS probe failed: handshake={:?} detail={}",
        probe.handshake,
        probe.detail
    );
    assert!(probe.tcp_connect_supported);
    assert_eq!(probe.udp_supported, Some(false));

    // A second connection should reuse the session pool inside one client.
    let config = meshvia_gateway::proxy::NativeProxyConfig {
        protocol: meshvia_gateway::proxy::ProxyProtocol::AnyTls,
        endpoint: live.endpoint.clone(),
        secret_reference: None,
        server_name: Some(live.sni.clone()),
        tls_insecure: live.insecure,
    };
    let client = anytls::AnyTlsClient::new(&config, &live.password, Duration::from_secs(15))
        .expect("AnyTLS client");
    let mut stream = client
        .connect(&ProxyTarget::new("example.com", 80).unwrap())
        .await
        .expect("AnyTLS stream");
    stream
        .write_all(b"GET / HTTP/1.0\r\nHost: example.com\r\nConnection: close\r\n\r\n")
        .await
        .expect("write request");
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
        .await
        .expect("response timeout")
        .expect("read response");
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.contains("HTTP/1."),
        "expected an HTTP response, got {} bytes: {:?}",
        response.len(),
        &text[..text.len().min(120)]
    );
    // Do not leak the URL in output.
    let _ = &live.raw;
}

#[tokio::test]
#[ignore = "requires MUX_ANYTLS_TEST_URL pointing at a real AnyTLS node"]
async fn live_anytls_reuses_one_session_for_sequential_streams() {
    let live = live_target();
    let config = meshvia_gateway::proxy::NativeProxyConfig {
        protocol: meshvia_gateway::proxy::ProxyProtocol::AnyTls,
        endpoint: live.endpoint.clone(),
        secret_reference: None,
        server_name: Some(live.sni.clone()),
        tls_insecure: live.insecure,
    };
    let client = anytls::AnyTlsClient::new(&config, &live.password, Duration::from_secs(15))
        .expect("client");
    let count = |label: &str| {
        let out = std::process::Command::new("/usr/sbin/lsof")
            .args([
                "-nP",
                "-iTCP",
                "-sTCP:ESTABLISHED",
                "-a",
                "-p",
                &std::process::id().to_string(),
            ])
            .output()
            .expect("lsof");
        let text = String::from_utf8_lossy(&out.stdout);
        let matching = text
            .lines()
            .filter(|line| line.contains(&live.endpoint.port.to_string()))
            .count();
        eprintln!(
            "{label}: established to port {} = {}",
            live.endpoint.port, matching
        );
        matching
    };
    for i in 0..4 {
        let target = ProxyTarget::new("example.com", 80).unwrap();
        let mut stream = client.connect(&target).await.expect("stream");
        stream
            .write_all(b"GET / HTTP/1.0\r\nHost: example.com\r\nConnection: close\r\n\r\n")
            .await
            .expect("write");
        let mut buf = [0u8; 64];
        let n = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut buf))
            .await
            .expect("timeout")
            .expect("read");
        assert!(n > 0 && String::from_utf8_lossy(&buf[..n]).contains("HTTP/1."));
        drop(stream);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let c = count(&format!("after stream {i}"));
        assert!(
            c <= 1,
            "sequential streams must share one session, saw {c} connections"
        );
    }
}

#[tokio::test]
#[ignore = "requires MUX_ANYTLS_TEST_URL pointing at a real AnyTLS node"]
async fn live_anytls_probe_and_concurrent_batches_do_not_leak_connections() {
    let live = live_target();
    let pid = std::process::id().to_string();
    let count = || {
        let out = std::process::Command::new("/usr/sbin/lsof")
            .args(["-nP", "-iTCP", "-sTCP:ESTABLISHED", "-a", "-p", &pid])
            .output()
            .expect("lsof");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|line| line.contains(&format!(":{}", live.endpoint.port)))
            .count()
    };
    let target = ProxyTarget::new("example.com", 80).unwrap();
    let before = count();
    let probe = anytls::probe(
        &live.endpoint,
        Some(&live.sni),
        live.insecure,
        &live.password,
        &target,
        Duration::from_secs(10),
    )
    .await;
    assert!(probe.is_available(), "probe failed: {}", probe.detail);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let after_probe = count();
    eprintln!("connections before={before} after_probe={after_probe}");
    assert!(after_probe <= before, "probe leaked an AnyTLS connection");

    let config = meshvia_gateway::proxy::NativeProxyConfig {
        protocol: meshvia_gateway::proxy::ProxyProtocol::AnyTls,
        endpoint: live.endpoint.clone(),
        secret_reference: None,
        server_name: Some(live.sni.clone()),
        tls_insecure: live.insecure,
    };
    let client = anytls::AnyTlsClient::new(&config, &live.password, Duration::from_secs(15))
        .expect("client");
    for round in 0..3 {
        let mut tasks = Vec::new();
        for _ in 0..12 {
            let client = client.clone();
            let target = target.clone();
            tasks.push(tokio::spawn(async move {
                let mut stream = client.connect(&target).await.expect("stream");
                stream
                    .write_all(b"GET / HTTP/1.0\r\nHost: example.com\r\nConnection: close\r\n\r\n")
                    .await
                    .expect("write");
                let mut buf = [0u8; 64];
                let _ = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut buf)).await;
                drop(stream);
            }));
        }
        for task in tasks {
            task.await.expect("task");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let c = count();
        eprintln!("round {round}: established to node = {c}");
        assert!(
            c <= before + 8,
            "round {round} idle cap failed: count={c} before={before}"
        );
    }
}
