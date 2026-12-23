//! Real TLS interop tests for the HTTPS-proxy and Trojan outbound protocols.
//!
//! Test servers use certificates signed by a controlled CA trusted through
//! `SSL_CERT_FILE` (the standard rustls-native-certs anchor override), so
//! upstream certificate verification stays enabled throughout. A wrong SNI or
//! wrong Trojan password is rejected by the real handshake.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::proxy::{
    connect_tunnel_with_credentials, probe_https_proxy, probe_trojan, trojan_password_hex,
    trojan_request_header, NativeProxyConfig, ProxyProtocol, ProxyTarget,
};
use meshvia_gateway::runtime::{
    GatewayConfig, GatewayOutboundConfig, GatewayOutboundKind, GatewayRuntime, GatewayState,
    SecretResolver,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_types::{ErrorCode, MeshError};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

struct TestAuthority {
    cert_pem: String,
    cert_der: rustls::pki_types::CertificateDer<'static>,
    key: KeyPair,
}

impl TestAuthority {
    fn generate(common_name: &str) -> Self {
        let key = KeyPair::generate().expect("generate CA key");
        let mut params = CertificateParams::new(Vec::new()).expect("CA params");
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, common_name);
        name.push(DnType::OrganizationName, "MuxLayer Test");
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.use_authority_key_identifier_extension = true;
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2036, 1, 1);
        let certificate = params.self_signed(&key).expect("self-sign CA");
        Self {
            cert_pem: certificate.pem(),
            cert_der: certificate.der().clone(),
            key,
        }
    }

    fn server_config(&self, host: &str) -> Arc<rustls::ServerConfig> {
        let key = KeyPair::generate().expect("leaf key");
        let mut params = CertificateParams::new(vec![host.to_owned()]).expect("leaf params");
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, host);
        params.distinguished_name = name;
        params.is_ca = IsCa::ExplicitNoCa;
        params.use_authority_key_identifier_extension = true;
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2036, 1, 1);
        let issuer = Issuer::from_ca_cert_der(&self.cert_der, &self.key).expect("CA issuer");
        let leaf = params.signed_by(&key, &issuer).expect("sign leaf");
        let chain = vec![leaf.der().clone(), self.cert_der.clone()];
        let private = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()),
        );
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_no_client_auth()
            .with_single_cert(chain, private)
            .expect("server config");
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(config)
    }
}

fn test_ca() -> &'static TestAuthority {
    static CA: OnceLock<TestAuthority> = OnceLock::new();
    CA.get_or_init(|| {
        let authority = TestAuthority::generate("MuxLayer Proxy Test CA");
        let path =
            std::env::temp_dir().join(format!("muxlayer-proxy-test-ca-{}.pem", std::process::id()));
        std::fs::write(&path, &authority.cert_pem).expect("write test CA");
        std::env::remove_var("SSL_CERT_DIR");
        std::env::set_var("SSL_CERT_FILE", &path);
        authority
    })
}

struct TestServer {
    addr: SocketAddr,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_echo() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 4096];
                        while let Ok(read) = stream.read(&mut buffer).await {
                            if read == 0 { break; }
                            if stream.write_all(&buffer[..read]).await.is_err() { break; }
                        }
                    });
                }
            }
        }
    });
    TestServer { addr, cancel, task }
}

/// Minimal HTTP origin that answers any request with a fixed 200 response.
async fn spawn_http_origin() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 4096];
                        let _ = stream.read(&mut buffer).await;
                        let _ = stream
                            .write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                            .await;
                    });
                }
            }
        }
    });
    TestServer { addr, cancel, task }
}

async fn read_until_headers(
    stream: &mut tokio_rustls::server::TlsStream<TcpStream>,
) -> Option<Vec<u8>> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    while buffer.len() < 16 * 1024 {
        if stream.read_exact(&mut byte).await.is_err() {
            return None;
        }
        buffer.push(byte[0]);
        if buffer.ends_with(b"\r\n\r\n") {
            return Some(buffer);
        }
    }
    None
}

async fn spawn_https_proxy_server(authority: &TestAuthority, host: &str) -> TestServer {
    let acceptor = tokio_rustls::TlsAcceptor::from(authority.server_config(host));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let acceptor = acceptor.clone();
                    tokio::spawn(async move {
                        let Ok(mut tls) = acceptor.accept(stream).await else { return };
                        let Some(headers) = read_until_headers(&mut tls).await else { return };
                        let text = String::from_utf8_lossy(&headers);
                        let first = text.lines().next().unwrap_or("");
                        let Some(target) = first.split_whitespace().nth(1) else { return };
                        let Ok(mut upstream) = TcpStream::connect(target).await else {
                            let _ = tls.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                            return;
                        };
                        if tls
                            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                            .await
                            .is_err()
                        {
                            return;
                        }
                        let _ = tokio::io::copy_bidirectional(&mut tls, &mut upstream).await;
                    });
                }
            }
        }
    });
    TestServer { addr, cancel, task }
}

async fn spawn_trojan_server(authority: &TestAuthority, host: &str, password: &str) -> TestServer {
    let acceptor = tokio_rustls::TlsAcceptor::from(authority.server_config(host));
    let expected_hex = trojan_password_hex(password);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let acceptor = acceptor.clone();
                    let expected_hex = expected_hex.clone();
                    tokio::spawn(async move {
                        let Ok(mut tls) = acceptor.accept(stream).await else { return };
                        let mut hexbuf = [0u8; 56];
                        if tls.read_exact(&mut hexbuf).await.is_err() {
                            return;
                        }
                        let mut crlf = [0u8; 2];
                        if tls.read_exact(&mut crlf).await.is_err() || &crlf != b"\r\n" {
                            return;
                        }
                        if String::from_utf8_lossy(&hexbuf) != expected_hex {
                            // Wrong password: silently close like a real Trojan server.
                            return;
                        }
                        let mut atyp = [0u8; 1];
                        if tls.read_exact(&mut atyp).await.is_err() {
                            return;
                        }
                        let host = match atyp[0] {
                            0x01 => {
                                let mut raw = [0u8; 4];
                                if tls.read_exact(&mut raw).await.is_err() { return; }
                                std::net::Ipv4Addr::from(raw).to_string()
                            }
                            0x04 => {
                                let mut raw = [0u8; 16];
                                if tls.read_exact(&mut raw).await.is_err() { return; }
                                std::net::Ipv6Addr::from(raw).to_string()
                            }
                            0x03 => {
                                let mut len = [0u8; 1];
                                if tls.read_exact(&mut len).await.is_err() { return; }
                                let mut raw = vec![0u8; len[0] as usize];
                                if tls.read_exact(&mut raw).await.is_err() { return; }
                                String::from_utf8(raw).unwrap_or_default()
                            }
                            _ => return,
                        };
                        let mut port = [0u8; 2];
                        if tls.read_exact(&mut port).await.is_err() { return; }
                        if tls.read_exact(&mut crlf).await.is_err() { return; }
                        let port = u16::from_be_bytes(port);
                        let Ok(mut upstream) = TcpStream::connect((host.as_str(), port)).await else {
                            return;
                        };
                        let _ = tokio::io::copy_bidirectional(&mut tls, &mut upstream).await;
                    });
                }
            }
        }
    });
    TestServer { addr, cancel, task }
}

fn endpoint(addr: SocketAddr) -> ProxyEndpoint {
    ProxyEndpoint {
        host: addr.ip().to_string(),
        port: addr.port(),
    }
}

fn config(
    protocol: ProxyProtocol,
    addr: SocketAddr,
    server_name: Option<&str>,
) -> NativeProxyConfig {
    NativeProxyConfig {
        protocol,
        endpoint: endpoint(addr),
        secret_reference: None,
        server_name: server_name.map(str::to_owned),
        tls_insecure: false,
    }
}

#[test]
fn trojan_header_encodes_all_address_types() {
    let password = "p@ss";
    let hex = trojan_password_hex(password);
    assert_eq!(hex.len(), 56);
    assert!(hex
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    let target = ProxyTarget::new("192.0.2.10", 443).unwrap();
    let header = trojan_request_header(password, &target).unwrap();
    assert_eq!(&header[..56], hex.as_bytes());
    assert_eq!(&header[56..58], b"\r\n");
    assert_eq!(header[58], 0x01);
    assert_eq!(&header[59..63], &[192, 0, 2, 10]);
    assert_eq!(&header[63..65], &443u16.to_be_bytes());
    assert_eq!(&header[65..], b"\r\n");

    let target = ProxyTarget::new("example.com", 80).unwrap();
    let header = trojan_request_header(password, &target).unwrap();
    assert_eq!(header[58], 0x03);
    assert_eq!(header[59], 11);
    assert_eq!(&header[60..71], b"example.com");

    let target = ProxyTarget::new("2001:db8::1", 8443).unwrap();
    let header = trojan_request_header(password, &target).unwrap();
    assert_eq!(header[58], 0x04);
    assert_eq!(header.len(), 56 + 2 + 1 + 16 + 2 + 2);
    assert!(trojan_request_header("", &target).is_err());
}

#[tokio::test]
async fn https_proxy_tunnel_round_trips_and_verifies_tls() {
    let ca = test_ca();
    let echo = spawn_echo().await;
    let proxy = spawn_https_proxy_server(ca, "proxy.test.local").await;
    let target = ProxyTarget::new("127.0.0.1", echo.addr.port()).unwrap();

    let good = config(
        ProxyProtocol::HttpsProxy,
        proxy.addr,
        Some("proxy.test.local"),
    );
    let mut tunnel =
        connect_tunnel_with_credentials(&good, None, None, &target, Duration::from_secs(3))
            .await
            .expect("HTTPS proxy tunnel");
    tunnel.write_all(b"through https proxy").await.unwrap();
    let mut buffer = [0u8; 19];
    tunnel.read_exact(&mut buffer).await.unwrap();
    assert_eq!(&buffer, b"through https proxy");

    // Wrong SNI must fail certificate verification (verification cannot be disabled).
    let wrong = config(ProxyProtocol::HttpsProxy, proxy.addr, None);
    let error =
        match connect_tunnel_with_credentials(&wrong, None, None, &target, Duration::from_secs(3))
            .await
        {
            Ok(_) => panic!("a certificate for another host must be rejected"),
            Err(error) => error,
        };
    assert_eq!(error.code, ErrorCode::HandshakeFailed);

    let probe = probe_https_proxy(
        &endpoint(proxy.addr),
        Some("proxy.test.local"),
        false,
        None,
        &target,
        Duration::from_secs(3),
    )
    .await;
    assert!(probe.is_available(), "{probe:?}");
    assert_eq!(probe.protocol, ProxyProtocol::HttpsProxy);
}

#[tokio::test]
async fn trojan_tunnel_round_trips_and_rejects_wrong_password() {
    let ca = test_ca();
    let echo = spawn_echo().await;
    let origin = spawn_http_origin().await;
    let server = spawn_trojan_server(ca, "trojan.test.local", "correct-password").await;
    let config_trojan = config(
        ProxyProtocol::Trojan,
        server.addr,
        Some("trojan.test.local"),
    );
    let echo_target = ProxyTarget::new("127.0.0.1", echo.addr.port()).unwrap();
    let mut tunnel = connect_tunnel_with_credentials(
        &config_trojan,
        None,
        Some("correct-password"),
        &echo_target,
        Duration::from_secs(3),
    )
    .await
    .expect("Trojan tunnel");
    tunnel.write_all(b"through trojan").await.unwrap();
    let mut buffer = [0u8; 14];
    tunnel.read_exact(&mut buffer).await.unwrap();
    assert_eq!(&buffer, b"through trojan");

    let http_target = ProxyTarget::new("127.0.0.1", origin.addr.port()).unwrap();
    let available = probe_trojan(
        &endpoint(server.addr),
        Some("trojan.test.local"),
        false,
        "correct-password",
        &http_target,
        Duration::from_secs(3),
    )
    .await;
    assert!(available.is_available(), "{available:?}");
    assert_eq!(available.protocol, ProxyProtocol::Trojan);
    assert_eq!(available.udp_supported, Some(false));

    let failed = probe_trojan(
        &endpoint(server.addr),
        Some("trojan.test.local"),
        false,
        "wrong-password",
        &http_target,
        Duration::from_secs(3),
    )
    .await;
    assert_eq!(
        failed.handshake,
        meshvia_gateway::proxy::ProxyHandshake::AuthenticationFailed,
        "{failed:?}"
    );
}

struct TestSecrets;

#[async_trait]
impl SecretResolver for TestSecrets {
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
        if reference == "test/trojan" {
            Ok(Zeroizing::new("correct-password".to_owned()))
        } else {
            Err(MeshError::with_context(
                ErrorCode::SecretStoreFailed,
                "missing test secret",
            ))
        }
    }
}

#[tokio::test]
async fn gateway_runtime_routes_through_trojan_outbound() {
    let ca = test_ca();
    let echo = spawn_echo().await;
    let server = spawn_trojan_server(ca, "trojan.test.local", "correct-password").await;

    let mut outbound = GatewayOutboundConfig {
        id: String::new(),
        label: "Trojan 测试节点".to_owned(),
        kind: GatewayOutboundKind::Trojan,
        endpoint: endpoint(server.addr),
        method: None,
        secret_reference: Some("test/trojan".to_owned()),
        server_name: Some("trojan.test.local".to_owned()),
        tls_insecure: false,
        enabled: true,
        subscription_id: None,
    };
    outbound.id = outbound.derived_id().unwrap().to_string();
    let config = GatewayConfig {
        enabled: true,
        listen_port: 0,
        default_outbound: None,
        mode: meshvia_gateway::policy::GatewayMode::Rule,
        rules: vec![meshvia_gateway::policy::GatewayRuleConfig {
            id: "local".to_owned(),
            kind: meshvia_gateway::policy::GatewayRuleKind::IpCidr,
            value: "127.0.0.1/32".to_owned(),
            target: meshvia_gateway::policy::RuleTarget::Outbound {
                id: outbound.id.clone(),
            },
            no_resolve: false,
        }],
        default_target: meshvia_gateway::policy::RuleTarget::Direct,
        outbounds: vec![outbound],
        subscriptions: Vec::new(),
        rule_sets: Vec::new(),
        groups: Vec::new(),
        app_ingresses: Vec::new(),
    };
    let runtime = GatewayRuntime::new(
        Arc::new(TestSecrets),
        meshvia_gateway::runtime::GatewayOptions::default(),
    );
    let status = runtime.apply(config).await.expect("apply gateway");
    assert_eq!(status.state, GatewayState::Running);
    let listen = status.listen.expect("listen address");

    let mut client = TcpStream::connect(listen).await.unwrap();
    let authority = format!("127.0.0.1:{}", echo.addr.port());
    client
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 4096 {
        client.read_exact(&mut byte).await.unwrap();
        head.push(byte[0]);
    }
    let head_text = String::from_utf8_lossy(&head);
    assert!(head_text.starts_with("HTTP/1.1 200"), "{head_text}");
    client.write_all(b"via gateway trojan").await.unwrap();
    let mut echo_buf = [0u8; 18];
    client.read_exact(&mut echo_buf).await.unwrap();
    assert_eq!(&echo_buf, b"via gateway trojan");

    let snapshot = runtime.connections();
    assert_eq!(snapshot.connections.len(), 1);
    let connection = &snapshot.connections[0];
    assert_eq!(
        connection.outbound_label.as_deref(),
        Some("Trojan 测试节点")
    );
    assert_eq!(connection.outbound_kind.as_deref(), Some("trojan"));
    assert!(connection.upload_bytes >= 18);
    assert!(connection.download_bytes >= 18);
    runtime.stop().await.unwrap();
}
