//! Opt-in checks against a real subscription YAML kept outside the repo.
//! Set `MUX_SUB_YAML_PATH` to a local Clash YAML and run with `--ignored`.
//! Output contains only counts and issue codes, never node credentials.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::runtime::{GatewayOptions, GatewayRuntime};
use meshvia_types::{ErrorCode, MeshError};
use muxlayer_network::clash::{import_clash_yaml, ImportOptions};
use muxlayer_network::compile::compile_profile;
use muxlayer_network::config::{ProxyProtocol, RuleKind};
use zeroize::Zeroizing;

struct MapSecrets(HashMap<String, Zeroizing<String>>);

#[async_trait]
impl meshvia_gateway::runtime::SecretResolver for MapSecrets {
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
        self.0.get(reference).cloned().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::SecretStoreFailed,
                format!("missing test secret {reference}"),
            )
        })
    }
}

#[test]
#[ignore = "requires MUX_SUB_YAML_PATH pointing at a real Clash subscription"]
fn real_clash_subscription_imports_and_compiles() {
    let path = std::env::var("MUX_SUB_YAML_PATH").expect("MUX_SUB_YAML_PATH required");
    let yaml = std::fs::read_to_string(&path).expect("read subscription yaml");
    let bundle = import_clash_yaml(
        &yaml,
        &ImportOptions {
            profile_name: "real-subscription".to_owned(),
            ..ImportOptions::default()
        },
    )
    .expect("import should parse");

    let profile = &bundle.profile;
    let mut protocols: BTreeMap<String, usize> = BTreeMap::new();
    for node in &profile.nodes {
        *protocols
            .entry(node.protocol.as_str().to_owned())
            .or_insert(0usize) += 1;
    }
    eprintln!("nodes={} protocols={protocols:?}", profile.nodes.len());
    eprintln!(
        "groups={} rules={} app_policies={} rule_sets={}",
        profile.groups.len(),
        profile.rules.len(),
        profile.app_policies.len(),
        profile.rule_sets.len()
    );
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for rule in &profile.rules {
        *kinds
            .entry(rule.kind.wire_label().to_owned())
            .or_insert(0usize) += 1;
    }
    eprintln!("rule kinds={kinds:?}");
    let mut severities: BTreeMap<String, usize> = BTreeMap::new();
    let mut codes: BTreeMap<String, usize> = BTreeMap::new();
    for issue in &bundle.report.issues {
        *severities
            .entry(format!("{:?}", issue.severity))
            .or_insert(0usize) += 1;
        if issue.severity != muxlayer_network::config::IssueSeverity::Info {
            *codes.entry(issue.code.clone()).or_insert(0usize) += 1;
        }
    }
    eprintln!("issues severities={severities:?}");
    eprintln!("issue codes={codes:?}");
    for issue in bundle
        .report
        .issues
        .iter()
        .filter(|issue| issue.severity == muxlayer_network::config::IssueSeverity::Blocking)
        .take(10)
    {
        eprintln!("blocking: {} {} {}", issue.code, issue.field, issue.message);
    }

    assert!(
        !profile.nodes.is_empty(),
        "real subscription should yield nodes"
    );
    assert!(
        profile
            .nodes
            .iter()
            .any(|node| node.protocol == ProxyProtocol::AnyTls),
        "real subscription should yield AnyTLS nodes"
    );
    assert!(profile.rules.iter().any(|rule| rule.kind == RuleKind::Port));

    let compiled = compile_profile(profile);
    match compiled {
        Ok(compiled) => {
            eprintln!(
                "compiled outbounds={} rules={} groups={}",
                compiled.config.outbounds.len(),
                compiled.config.rules.len(),
                compiled.config.groups.len()
            );
            assert_eq!(compiled.config.outbounds.len(), profile.nodes.len());
            assert!(!compiled.config.rules.is_empty());
        }
        Err(issues) => {
            for issue in issues.iter().take(10) {
                eprintln!(
                    "compile blocking: {} {} {}",
                    issue.code, issue.field, issue.message
                );
            }
            panic!("compile_profile failed with {} issues", issues.len());
        }
    }
}

#[tokio::test]
#[ignore = "requires MUX_SUB_YAML_PATH and outbound internet"]
async fn real_subscription_gateway_carries_https_requests() {
    let path = std::env::var("MUX_SUB_YAML_PATH").expect("MUX_SUB_YAML_PATH required");
    let yaml = std::fs::read_to_string(&path).expect("read subscription yaml");
    let bundle = import_clash_yaml(
        &yaml,
        &ImportOptions {
            profile_name: "real-subscription".to_owned(),
            ..ImportOptions::default()
        },
    )
    .expect("import");
    let secrets: HashMap<String, Zeroizing<String>> = bundle
        .pending_secrets
        .iter()
        .map(|secret| {
            (
                secret.reference.clone(),
                Zeroizing::new(secret.value.clone()),
            )
        })
        .collect();
    let compiled = compile_profile(&bundle.profile).expect("compile profile");
    let runtime = GatewayRuntime::new(
        Arc::new(MapSecrets(secrets)),
        GatewayOptions {
            probe_timeout: Duration::from_secs(8),
            ..GatewayOptions::default()
        },
    );
    let status = runtime.apply(compiled.config).await.expect("apply gateway");
    eprintln!(
        "gateway state={:?} listen={:?}",
        status.state, status.listen
    );
    let listen = status.listen.expect("listen address");
    let proxy_url = format!("http://{listen}");
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(&proxy_url).expect("proxy url"))
        .timeout(Duration::from_secs(25))
        .build()
        .expect("client");
    let response = client
        .get("https://example.com/")
        .send()
        .await
        .expect("https request through gateway");
    eprintln!("example.com status={}", response.status());
    assert_eq!(response.status().as_u16(), 200);
    let body = response.text().await.expect("body");
    eprintln!(
        "body has Example Domain: {}",
        body.contains("Example Domain")
    );
    assert!(body.contains("Example Domain"));

    let ip_response = client
        .get("https://api.ipify.org/")
        .send()
        .await
        .expect("egress ip request");
    let egress = ip_response.text().await.expect("egress ip");
    eprintln!("egress ip via gateway = {}", egress.trim());
    assert!(!egress.trim().is_empty());

    let snapshot = runtime.connections();
    for connection in snapshot.connections.iter().take(5) {
        eprintln!(
            "connection target={}:{} rule={} outbound={} kind={}",
            connection.target_host,
            connection.target_port,
            connection.rule_label.as_deref().unwrap_or("?"),
            connection.outbound_label.as_deref().unwrap_or("?"),
            connection.outbound_kind.as_deref().unwrap_or("?"),
        );
    }
    assert!(snapshot
        .connections
        .iter()
        .any(|connection| connection.outbound_kind.as_deref() == Some("anytls")));
    runtime.stop().await.expect("stop gateway");
}

#[tokio::test]
#[ignore = "requires MUX_SUB_YAML_PATH and outbound internet"]
async fn real_subscription_doh_resolves_uncached_domestic_domain() {
    let path = std::env::var("MUX_SUB_YAML_PATH").expect("MUX_SUB_YAML_PATH required");
    let yaml = std::fs::read_to_string(&path).expect("read subscription yaml");
    let bundle = import_clash_yaml(
        &yaml,
        &ImportOptions {
            profile_name: "real-subscription".to_owned(),
            ..ImportOptions::default()
        },
    )
    .expect("import");
    let runtime = muxlayer_network::dns::DnsRuntime::new(bundle.profile.dns.clone());
    match runtime.lookup("mcs.doubao.com").await {
        Ok(result) => eprintln!("lookup ok: {:?} via {:?}", result.addresses, result.source),
        Err(error) => panic!("lookup failed: {error} detail={:?}", error.detail),
    }
}

#[tokio::test]
#[ignore = "requires MUX_SUB_YAML_PATH and outbound internet"]
async fn real_subscription_gateway_sequential_requests_do_not_leak_anytls_connections() {
    let path = std::env::var("MUX_SUB_YAML_PATH").expect("MUX_SUB_YAML_PATH required");
    let yaml = std::fs::read_to_string(&path).expect("read subscription yaml");
    let bundle = import_clash_yaml(
        &yaml,
        &ImportOptions {
            profile_name: "leak-check".to_owned(),
            ..ImportOptions::default()
        },
    )
    .expect("import");
    let secrets: HashMap<String, Zeroizing<String>> = bundle
        .pending_secrets
        .iter()
        .map(|s| (s.reference.clone(), Zeroizing::new(s.value.clone())))
        .collect();
    let mut compiled = compile_profile(&bundle.profile).expect("compile");
    compiled.config.listen_port = 0;
    let runtime = GatewayRuntime::new(
        Arc::new(MapSecrets(secrets)),
        GatewayOptions {
            probe_timeout: Duration::from_secs(8),
            ..GatewayOptions::default()
        },
    );
    let status = runtime.apply(compiled.config).await.expect("apply");
    let listen = status.listen.expect("listen");
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://{listen}")).unwrap())
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let pid = std::process::id().to_string();
    let count = || {
        let out = std::process::Command::new("/usr/sbin/lsof")
            .args(["-nP", "-iTCP", "-sTCP:ESTABLISHED", "-a", "-p", &pid])
            .output()
            .expect("lsof");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains("14.116.") || l.contains(":575") || l.contains(":57"))
            .count()
    };
    let mut ok = 0;
    for i in 0..15 {
        let resp = client.get("https://example.com/").send().await;
        if let Ok(r) = resp {
            if r.status().as_u16() == 200 {
                ok += 1;
            }
        }
        if i % 3 == 2 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            eprintln!("after {} requests: anytls established={}", i + 1, count());
        }
    }
    assert_eq!(ok, 15);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = count();
    eprintln!("final anytls established={after}");
    runtime.stop().await.expect("stop");
    assert!(after <= 10, "gateway path leaked AnyTLS sessions: {after}");
}

#[tokio::test]
#[ignore = "requires MUX_SUB_YAML_PATH and outbound internet"]
async fn real_subscription_gateway_abandoned_connect_tunnels_release_anytls_streams() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let path = std::env::var("MUX_SUB_YAML_PATH").expect("MUX_SUB_YAML_PATH required");
    let yaml = std::fs::read_to_string(&path).expect("read subscription yaml");
    let bundle = import_clash_yaml(
        &yaml,
        &ImportOptions {
            profile_name: "tunnel-close".to_owned(),
            ..ImportOptions::default()
        },
    )
    .expect("import");
    let secrets: HashMap<String, Zeroizing<String>> = bundle
        .pending_secrets
        .iter()
        .map(|s| (s.reference.clone(), Zeroizing::new(s.value.clone())))
        .collect();
    let mut compiled = compile_profile(&bundle.profile).expect("compile");
    compiled.config.listen_port = 0;
    let runtime = GatewayRuntime::new(
        Arc::new(MapSecrets(secrets)),
        GatewayOptions {
            probe_timeout: Duration::from_secs(8),
            ..GatewayOptions::default()
        },
    );
    let status = runtime.apply(compiled.config).await.expect("apply");
    let listen = status.listen.expect("listen");
    let pid = std::process::id().to_string();
    let count = || {
        let out = std::process::Command::new("/usr/sbin/lsof")
            .args(["-nP", "-iTCP", "-sTCP:ESTABLISHED", "-a", "-p", &pid])
            .output()
            .expect("lsof");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains("14.116."))
            .count()
    };
    for round in 0..4 {
        for _ in 0..6 {
            let mut stream = tokio::net::TcpStream::connect(listen)
                .await
                .expect("connect gateway");
            stream
                .write_all(b"CONNECT example.com:80 HTTP/1.1\r\nHost: example.com:80\r\n\r\n")
                .await
                .expect("write connect");
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && head.len() < 4096 {
                stream.read_exact(&mut byte).await.expect("read head");
                head.push(byte[0]);
            }
            assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));
            // Abandon the tunnel without closing the upstream half first.
            drop(stream);
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        let c = count();
        eprintln!("round {round}: anytls established after 6 abandoned tunnels = {c}");
        assert!(c <= 12, "abandoned tunnels leaked AnyTLS sessions: {c}");
    }
    runtime.stop().await.expect("stop");
}
