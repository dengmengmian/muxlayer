//! Controlled HTTPS acceptance tests for the real interception path.
//!
//! Every test runs a local HTTPS origin with a certificate signed by a test CA
//! that is explicitly trusted for this process through `SSL_CERT_FILE` (the
//! standard `rustls-native-certs` trust anchor override). That is the test
//! equivalent of a publicly trusted origin: upstream verification is still
//! performed, and a certificate signed by an unrelated CA is still rejected.
//!
//! The client trusts the debug CA explicitly (as the UI instructs for the
//! debugging CA) and, for the blind-tunnel case, trusts the origin CA instead
//! so a successful handshake proves the tunnel was not decrypted.
//!
//! The CONNECT router maps the test hostname to the local origin address the
//! way a hosts entry would; the route decision, outbound label and connection
//! record come from the same `InboundServer` → router → TLS termination path
//! the app runs.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use meshvia_gateway::connections::{
    ConnectionStatus, ConnectionTracker, ConnectionView, FailureCategory, NoProcessLookup,
    OutboundRef, RuleRef,
};
use meshvia_gateway::https_debug::{
    build_response_head, content_length, parse_request_head, read_head, DebugCa, HttpRequestView,
    HttpsDebugSettings, MAX_HTTP_HEAD,
};
use meshvia_gateway::https_intercept::{failure_kind, HttpsDebugRuntime};
use meshvia_gateway::inbound::{
    InboundLimits, InboundOutbound, InboundServer, IngressRouter, ProxyStream, RouteDecision,
    RouteFailure, RouterSlot,
};
use meshvia_gateway::outbound::OutboundId;
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::sgmodule::{parse_module, InstalledModule, ModuleRegistry};
use meshvia_types::{ErrorCode, MeshError};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const ORIGINAL_JSON: &str = r#"{"origin":true,"value":"original"}"#;
const REWRITTEN_JSON: &str = r#"{"origin":true,"value":"rewritten","module":"m-test"}"#;

const REWRITE_MODULE: &str = r#"
#!name=改写验证
#!desc=受控模块启停验收
[MITM]
hostname = app.test.local
[Rule]
DOMAIN,app.test.local,PROXY
[Script]
http-request = $done({ headers: Object.assign({}, $request.headers, { "X-Meshvia-Probe": "rewritten" }) }); , req.js
http-response = var b = JSON.parse($response.body); b.value = "rewritten"; b.module = "m-test"; $done({ body: JSON.stringify(b) }); , resp.js
"#;

// ---- test origin CA + local HTTPS origin ---------------------------------

struct OriginAuthority {
    cert_pem: String,
    cert_der: rustls::pki_types::CertificateDer<'static>,
    key: KeyPair,
}

impl OriginAuthority {
    fn generate(common_name: &str) -> Self {
        let key = KeyPair::generate().expect("generate CA key");
        let mut params = CertificateParams::new(Vec::new()).expect("CA params");
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, common_name);
        name.push(DnType::OrganizationName, "MeshVia Test");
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

/// The CA trusted for upstream TLS in this test process.
///
/// `rustls-native-certs` honors `SSL_CERT_FILE`; setting it before the
/// production `upstream_tls_config()` lazily initializes keeps upstream
/// verification enabled while anchoring it to the controlled origin CA.
fn origin_ca() -> &'static OriginAuthority {
    static CA: OnceLock<OriginAuthority> = OnceLock::new();
    CA.get_or_init(|| {
        let authority = OriginAuthority::generate("MeshVia Controlled Origin CA");
        let path = std::env::temp_dir().join(format!(
            "meshvia-controlled-origin-ca-{}.pem",
            std::process::id()
        ));
        std::fs::write(&path, &authority.cert_pem).expect("write test origin CA");
        std::env::remove_var("SSL_CERT_DIR");
        std::env::set_var("SSL_CERT_FILE", &path);
        authority
    })
}

#[derive(Debug, Clone)]
struct OriginRecord {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl OriginRecord {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

struct TestOrigin {
    addr: SocketAddr,
    records: Arc<Mutex<Vec<OriginRecord>>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl TestOrigin {
    async fn start(
        authority: &OriginAuthority,
        host: &str,
        response_body: impl Into<String>,
    ) -> Self {
        let response_body = response_body.into();
        let acceptor = tokio_rustls::TlsAcceptor::from(authority.server_config(host));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind controlled origin");
        let addr = listener.local_addr().expect("origin addr");
        let records = Arc::new(Mutex::new(Vec::new()));
        let records_for_task = records.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    accepted = listener.accept() => {
                        let (stream, _) = match accepted {
                            Ok(value) => value,
                            Err(_) => break,
                        };
                        let acceptor = acceptor.clone();
                        let records = records_for_task.clone();
                        let response_body = response_body.clone();
                        tokio::spawn(async move {
                            let Ok(tls) = acceptor.accept(stream).await else {
                                return;
                            };
                            let (read_half, mut write_half) = tokio::io::split(tls);
                            let mut reader = BufReader::new(read_half);
                            let Ok(head) = read_head(&mut reader, MAX_HTTP_HEAD).await else {
                                return;
                            };
                            let Ok(request) = parse_request_head(&head) else {
                                return;
                            };
                            let mut body = Vec::new();
                            if let Some(length) = content_length(&request.headers) {
                                body.resize(length, 0);
                                if reader.read_exact(&mut body).await.is_err() {
                                    return;
                                }
                            }
                            records
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push(OriginRecord {
                                    method: request.method.clone(),
                                    path: request.uri.clone(),
                                    headers: request.headers.clone(),
                                    body,
                                });
                            let headers = vec![
                                ("Content-Type".to_owned(), "application/json".to_owned()),
                                (
                                    "Content-Length".to_owned(),
                                    response_body.len().to_string(),
                                ),
                                ("Connection".to_owned(), "close".to_owned()),
                            ];
                            let response = build_response_head(200, "OK", &headers);
                            let _ = write_half.write_all(&response).await;
                            let _ = write_half.write_all(response_body.as_bytes()).await;
                            let _ = write_half.shutdown().await;
                        });
                    }
                }
            }
        });
        Self {
            addr,
            records,
            cancel,
            task,
        }
    }

    fn records(&self) -> Vec<OriginRecord> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    async fn wait_records(&self, expected: usize) -> Vec<OriginRecord> {
        for _ in 0..80 {
            let records = self.records();
            if records.len() >= expected {
                return records;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        self.records()
    }

    async fn shutdown(self) {
        self.cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.task).await;
    }
}

// ---- proxy harness --------------------------------------------------------

struct MappedOutbound {
    id: OutboundId,
    origin: SocketAddr,
    fail: bool,
}

#[async_trait::async_trait]
impl InboundOutbound for MappedOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }

    async fn connect(&self, _target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        if self.fail {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "controlled outbound failure",
            ));
        }
        let stream = TcpStream::connect(self.origin).await.map_err(|error| {
            MeshError::with_context(ErrorCode::PlatformIo, format!("origin dial: {error}"))
        })?;
        Ok(Box::pin(stream))
    }
}

struct TestRouter {
    rule_label: String,
    outbound_label: String,
    outbound_kind: String,
    connector: Arc<dyn InboundOutbound>,
}

#[async_trait::async_trait]
impl IngressRouter for TestRouter {
    async fn route(&self, _target: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
        Ok(RouteDecision {
            rule: RuleRef {
                id: "test-rule".to_owned(),
                label: self.rule_label.clone(),
            },
            outbound: OutboundRef {
                id: "test-outbound".to_owned(),
                label: self.outbound_label.clone(),
                kind: self.outbound_kind.clone(),
            },
            connector: self.connector.clone(),
            resolved_ips: Vec::new(),
        })
    }
}

struct Harness {
    listen: SocketAddr,
    runtime: Arc<HttpsDebugRuntime>,
    ca: Arc<DebugCa>,
    tracker: Arc<ConnectionTracker>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

struct HarnessOptions<'a> {
    origin: SocketAddr,
    authorized: &'a [&'a str],
    module: Option<(&'a str, bool)>,
    rule_label: &'a str,
    outbound_label: &'a str,
    fail_outbound: bool,
}

impl Harness {
    async fn start(options: HarnessOptions<'_>) -> Self {
        // Ensure the shared origin CA is installed as the upstream trust anchor
        // before any upstream TLS connection can initialize `upstream_tls_config`.
        let _ = origin_ca();
        let ca = Arc::new(DebugCa::generate().expect("generate debug CA"));
        let runtime = Arc::new(HttpsDebugRuntime::new(HttpsDebugSettings {
            enabled: true,
            authorized_hosts: options
                .authorized
                .iter()
                .map(|host| (*host).to_owned())
                .collect(),
            max_body_bytes: 64 * 1024,
            max_records: 512,
        }));
        runtime.install_ca(ca.clone());
        if let Some((text, enabled)) = options.module {
            let manifest = parse_module(text).expect("parse module");
            let module = InstalledModule {
                id: "m-test".to_owned(),
                name: manifest.name.clone(),
                enabled,
                manifest,
                approved_external: Vec::new(),
                imported_at_ms: 1,
                error: None,
            };
            let mut registry = ModuleRegistry::default();
            registry.upsert(module);
            runtime
                .replace_modules(registry)
                .expect("activate module set");
        }
        let connector: Arc<dyn InboundOutbound> = Arc::new(MappedOutbound {
            id: OutboundId::parse("test-outbound").unwrap(),
            origin: options.origin,
            fail: options.fail_outbound,
        });
        let router = RouterSlot::new(Arc::new(TestRouter {
            rule_label: options.rule_label.to_owned(),
            outbound_label: options.outbound_label.to_owned(),
            outbound_kind: "direct".to_owned(),
            connector,
        }));
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let server = InboundServer::bind_routed_with_debug(
            "127.0.0.1:0".parse().unwrap(),
            router,
            InboundLimits::default(),
            tracker.clone(),
            Some(runtime.clone()),
        )
        .await
        .expect("bind ingress");
        let listen = server.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let _ = server.run(token).await;
        });
        Self {
            listen,
            runtime,
            ca,
            tracker,
            cancel,
            task,
        }
    }

    fn client_config(
        &self,
        trust_debug_ca: bool,
        trust_origin_ca: bool,
        alpn: &[&[u8]],
    ) -> Arc<rustls::ClientConfig> {
        let mut pems = Vec::new();
        if trust_debug_ca {
            pems.push(self.ca.cert_pem().to_owned());
        }
        if trust_origin_ca {
            pems.push(origin_ca().cert_pem.clone());
        }
        client_config(&pems, alpn)
    }

    async fn wait_capture_async(&self, expected: usize) -> Vec<HttpRequestView> {
        for _ in 0..80 {
            let captured = self.runtime.requests();
            if captured.len() >= expected {
                return captured;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        self.runtime.requests()
    }

    async fn wait_connection(&self, host: &str) -> ConnectionView {
        for _ in 0..80 {
            let snapshot = self.tracker.snapshot();
            if let Some(view) = snapshot.connections.iter().find(|connection| {
                connection.target_host == host && connection.ended_at_ms.is_some()
            }) {
                return view.clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        self.tracker
            .snapshot()
            .connections
            .into_iter()
            .find(|connection| connection.target_host == host)
            .expect("connection recorded")
    }

    async fn stop(self) {
        self.cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.task).await;
    }
}

fn client_config(pems: &[String], alpn: &[&[u8]]) -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    for pem in pems {
        roots
            .add(rustls::pki_types::CertificateDer::from(pem_to_der(pem)))
            .expect("add trusted root");
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|value| value.to_vec()).collect();
    Arc::new(config)
}

fn pem_to_der(pem: &str) -> Vec<u8> {
    use base64::Engine;
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .expect("valid PEM body")
}

async fn open_connect(listen: SocketAddr, host: &str) -> (String, TcpStream) {
    let mut tunnel = TcpStream::connect(listen).await.expect("connect ingress");
    tunnel
        .write_all(format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").as_bytes())
        .await
        .expect("write CONNECT");
    let mut head = Vec::new();
    let mut chunk = [0u8; 128];
    loop {
        let read = tunnel
            .read(&mut chunk)
            .await
            .expect("read CONNECT response");
        assert!(read > 0, "CONNECT closed before a response");
        head.extend_from_slice(&chunk[..read]);
        if head.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let status = text.lines().next().unwrap_or_default().to_owned();
    (status, tunnel)
}

async fn tls_connect(
    tunnel: TcpStream,
    config: Arc<rustls::ClientConfig>,
    host: &str,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, std::io::Error> {
    tokio_rustls::TlsConnector::from(config)
        .connect(
            rustls::pki_types::ServerName::try_from(host.to_owned()).expect("server name"),
            tunnel,
        )
        .await
}

async fn send_through(
    listen: SocketAddr,
    host: &str,
    config: Arc<rustls::ClientConfig>,
    request: &[u8],
) -> Result<Vec<u8>, String> {
    let (status, tunnel) = open_connect(listen, host).await;
    assert!(
        status.starts_with("HTTP/1.1 200"),
        "CONNECT failed: {status}"
    );
    let tls = tls_connect(tunnel, config, host)
        .await
        .map_err(|e| e.to_string())?;
    let (mut read_half, mut write_half) = tokio::io::split(tls);
    write_half
        .write_all(request)
        .await
        .map_err(|error| error.to_string())?;
    let mut response = Vec::new();
    read_half
        .read_to_end(&mut response)
        .await
        .map_err(|error| error.to_string())?;
    Ok(response)
}

fn split_response(raw: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(raw).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("response has no head/body separator: {text}"));
    (head.to_owned(), body.to_owned())
}

fn simple_get(path: &str, host: &str, extra_headers: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra_headers}Connection: close\r\n\r\n")
        .into_bytes()
}

fn module_script(module_name: &str, script: &str) -> String {
    format!(
        "#!name={module_name}\n[MITM]\nhostname = app.test.local\n[Script]\nhttp-request = {script} , probe.js\n"
    )
}

// ---- R1/R2: capture authorized, keep unauthorized blind -------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r1_authorized_request_is_captured_with_rule_and_egress() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: None,
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/json", "app.test.local", "X-Client-Probe: original\r\n"),
    )
    .await
    .expect("request through authorized host");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, ORIGINAL_JSON);

    let captured = harness.wait_capture_async(1).await;
    assert_eq!(captured.len(), 1);
    let record = &captured[0];
    assert_eq!(record.method, "GET");
    assert_eq!(record.host, "app.test.local");
    assert_eq!(record.status, Some(200));
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "DIRECT");
    assert!(record.failure.is_none(), "{:?}", record.failure);
    assert!(record.failure_kind.is_none());

    let connection = harness.wait_connection("app.test.local").await;
    assert_eq!(connection.rule_label.as_deref(), Some("测试规则"));
    assert_eq!(connection.outbound_label.as_deref(), Some("DIRECT"));
    assert_eq!(connection.status, ConnectionStatus::Closed);

    harness.stop().await;
    origin.shutdown().await;
}

/// R2: debugging is enabled and a CA is installed, but this host is **not**
/// authorized. The client verifies the real origin certificate (it does not
/// trust the debug CA), gets HTTP 200 and the original body, the route keeps
/// its original egress, and no capture record exists for the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r2_unauthorized_host_keeps_blind_tunnel_and_is_not_captured() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "unauthorized.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        // Debugging is on, but only a different host is authorized.
        authorized: &["authorized.test.local"],
        module: None,
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    // Trust only the origin CA: if the proxy decrypted, the debug leaf would be
    // rejected and this handshake could not succeed.
    let config = harness.client_config(false, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "unauthorized.test.local",
        config,
        &simple_get(
            "/json",
            "unauthorized.test.local",
            "X-Client-Probe: original\r\n",
        ),
    )
    .await
    .expect("TLS through the blind tunnel verifies against the real origin CA");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, ORIGINAL_JSON);

    let records = origin.wait_records(1).await;
    assert_eq!(records[0].method, "GET");
    assert_eq!(records[0].path, "/json");
    assert_eq!(records[0].header("X-Client-Probe"), Some("original"));

    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        harness.runtime.requests().is_empty(),
        "an unauthorized host must produce no capture record: {:?}",
        harness.runtime.requests()
    );

    let connection = harness.wait_connection("unauthorized.test.local").await;
    assert_eq!(connection.rule_label.as_deref(), Some("测试规则"));
    assert_eq!(connection.outbound_label.as_deref(), Some("DIRECT"));
    assert_eq!(connection.status, ConnectionStatus::Closed);

    harness.stop().await;
    origin.shutdown().await;
}

// ---- module off → on → off against the same controlled origin -------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn r3_module_disabled_enabled_disabled_rewrites_then_restores() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: Some((REWRITE_MODULE, false)),
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let request = simple_get("/json", "app.test.local", "X-Client-Probe: original\r\n");

    // Stage 1: module disabled -> original header and JSON.
    let raw = send_through(harness.listen, "app.test.local", config.clone(), &request)
        .await
        .expect("stage 1 request");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, ORIGINAL_JSON, "stage 1 must return the original JSON");
    let records = origin.wait_records(1).await;
    assert_eq!(records[0].header("X-Client-Probe"), Some("original"));
    assert_eq!(records[0].header("X-Meshvia-Probe"), None);
    let captured = harness.wait_capture_async(1).await;
    assert_eq!(captured[0].modules, Vec::<String>::new());
    assert!(captured[0].scripts.is_empty());
    assert_eq!(captured[0].rule_label, "测试规则");
    assert_eq!(captured[0].outbound_label, "DIRECT");

    // Stage 2: enable the module -> rewritten header at origin, rewritten JSON
    // at client, capture attributes rule/egress/module/script results.
    let mut registry = harness.runtime.modules();
    let mut module = registry.installed()[0].clone();
    module.enabled = true;
    registry.upsert(module);
    harness
        .runtime
        .replace_modules(registry)
        .expect("enable module");
    harness.runtime.clear_capture();
    let raw = send_through(harness.listen, "app.test.local", config.clone(), &request)
        .await
        .expect("stage 2 request");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(
        body, REWRITTEN_JSON,
        "stage 2 must return the rewritten JSON"
    );
    let records = origin.wait_records(2).await;
    assert_eq!(
        records[1].header("X-Meshvia-Probe"),
        Some("rewritten"),
        "the origin must receive the rewritten header"
    );
    assert_eq!(records[1].header("X-Client-Probe"), Some("original"));
    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "DIRECT");
    assert_eq!(record.modules, vec!["改写验证".to_owned()]);
    assert_eq!(record.scripts.len(), 2);
    let request_run = record
        .scripts
        .iter()
        .find(|script| script.stage == "http-request")
        .expect("request script recorded");
    assert_eq!(request_run.outcome, "applied");
    assert!(request_run.changed.iter().any(|field| field == "headers"));
    let response_run = record
        .scripts
        .iter()
        .find(|script| script.stage == "http-response")
        .expect("response script recorded");
    assert_eq!(response_run.outcome, "applied");
    assert!(response_run.changed.iter().any(|field| field == "body"));
    let connection = harness.wait_connection("app.test.local").await;
    assert_eq!(connection.rule_label.as_deref(), Some("测试规则"));
    assert_eq!(connection.outbound_label.as_deref(), Some("DIRECT"));

    // Stage 3: disable again -> original header and JSON are restored.
    let mut registry = harness.runtime.modules();
    let mut module = registry.installed()[0].clone();
    module.enabled = false;
    registry.upsert(module);
    harness
        .runtime
        .replace_modules(registry)
        .expect("disable module");
    harness.runtime.clear_capture();
    let raw = send_through(harness.listen, "app.test.local", config, &request)
        .await
        .expect("stage 3 request");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(
        body, ORIGINAL_JSON,
        "stage 3 must restore the original JSON"
    );
    let records = origin.wait_records(3).await;
    assert_eq!(records[2].header("X-Meshvia-Probe"), None);
    assert_eq!(records[2].header("X-Client-Probe"), Some("original"));
    let captured = harness.wait_capture_async(1).await;
    assert!(captured[0].modules.is_empty());
    assert!(captured[0].scripts.is_empty());
    assert_eq!(captured[0].outbound_label, "DIRECT");

    harness.stop().await;
    origin.shutdown().await;
}

// ---- distinct failure classes ---------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failure_client_rejecting_debug_ca_is_distinguished() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: None,
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    // The client trusts only the origin CA, so it rejects the debug CA leaf.
    let config = harness.client_config(false, true, &[b"http/1.1"]);
    let (status, tunnel) = open_connect(harness.listen, "app.test.local").await;
    assert!(status.starts_with("HTTP/1.1 200"));
    let result = tls_connect(tunnel, config, "app.test.local").await;
    assert!(result.is_err(), "client must reject the untrusted debug CA");

    let captured = harness.wait_capture_async(1).await;
    assert_eq!(captured.len(), 1);
    let record = &captured[0];
    assert_eq!(
        record.failure_kind.as_deref(),
        Some(failure_kind::CLIENT_REJECTED_CA)
    );
    let failure = record.failure.clone().expect("failure text");
    assert!(failure.contains("客户端拒绝调试 CA"), "{failure}");
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "DIRECT");

    let snapshot = harness.tracker.snapshot();
    let connection = snapshot
        .connections
        .iter()
        .find(|connection| connection.target_host == "app.test.local")
        .expect("connection");
    assert_eq!(connection.status, ConnectionStatus::Failed);
    let failure = connection.failure.as_ref().expect("connection failure");
    assert_eq!(failure.category, FailureCategory::HandshakeFailed);
    assert_eq!(failure.code.as_deref(), Some("tls_verification_failed"));

    assert!(
        origin.records().is_empty(),
        "upstream must not be contacted"
    );
    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failure_upstream_certificate_verification_is_distinguished() {
    // The origin uses a certificate signed by a CA this process does not trust.
    let untrusted = OriginAuthority::generate("Unrelated Untrusted CA");
    let origin = TestOrigin::start(&untrusted, "app.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: None,
        rule_label: "测试规则",
        outbound_label: "节点 A",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/json", "app.test.local", ""),
    )
    .await
    .expect("client still completes TLS with the trusted debug CA");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 502"), "{head}");
    assert!(body.contains("上游证书验证失败"), "{body}");

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(
        record.failure_kind.as_deref(),
        Some(failure_kind::UPSTREAM_TLS)
    );
    let failure = record.failure.clone().expect("failure text");
    assert!(failure.contains("上游证书验证失败"), "{failure}");
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "节点 A");

    let connection = harness.wait_connection("app.test.local").await;
    assert_eq!(connection.status, ConnectionStatus::Failed);
    assert_eq!(connection.outbound_label.as_deref(), Some("节点 A"));
    let failure = connection.failure.as_ref().expect("connection failure");
    assert_eq!(failure.category, FailureCategory::HandshakeFailed);
    assert!(
        origin.records().is_empty(),
        "the untrusted origin must receive nothing"
    );

    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failure_protocol_unsupported_is_distinguished() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: None,
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let (status, tunnel) = open_connect(harness.listen, "app.test.local").await;
    assert!(status.starts_with("HTTP/1.1 200"));
    let tls = tls_connect(tunnel, config, "app.test.local")
        .await
        .expect("TLS with http/1.1 ALPN");
    let (mut read_half, mut write_half) = tokio::io::split(tls);
    write_half
        .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")
        .await
        .unwrap();
    let mut response = Vec::new();
    read_half.read_to_end(&mut response).await.unwrap();
    let (head, _) = split_response(&response);
    assert!(head.starts_with("HTTP/1.1 505"), "{head}");

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(
        record.failure_kind.as_deref(),
        Some(failure_kind::PROTOCOL_UNSUPPORTED)
    );
    assert!(record
        .failure
        .as_deref()
        .unwrap_or_default()
        .contains("协议不支持"));
    let connection = harness.wait_connection("app.test.local").await;
    let failure = connection.failure.as_ref().expect("connection failure");
    assert_eq!(failure.category, FailureCategory::Unsupported);
    assert_eq!(failure.code.as_deref(), Some("platform_unsupported"));
    assert!(origin.records().is_empty());

    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_outbound_keeps_the_rule_egress_and_never_falls_back_to_direct() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: None,
        rule_label: "测试规则",
        outbound_label: "节点 A",
        fail_outbound: true,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/json", "app.test.local", ""),
    )
    .await
    .expect("client receives the proxy failure response");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 502"), "{head}");
    assert!(body.contains("节点 A"), "{body}");

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(
        record.failure_kind.as_deref(),
        Some(failure_kind::UPSTREAM_CONNECT)
    );
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "节点 A");
    assert!(record.notes.iter().any(|note| note.contains("未回退直连")));
    let connection = harness.wait_connection("app.test.local").await;
    assert_eq!(connection.outbound_label.as_deref(), Some("节点 A"));
    let failure = connection.failure.as_ref().expect("connection failure");
    assert_eq!(failure.category, FailureCategory::TargetUnreachable);
    assert!(origin.records().is_empty());

    harness.stop().await;
    origin.shutdown().await;
}

// ---- script boundaries: actual request outcome + truthful capture ---------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn script_timeout_leaves_request_and_egress_unchanged() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let module = module_script(
        "超时脚本",
        "var deadline = Date.now(); while (true) {} $done({ headers: $request.headers });",
    );
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: Some((&module, true)),
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/json", "app.test.local", "X-Client-Probe: original\r\n"),
    )
    .await
    .expect("request still completes after script timeout");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, ORIGINAL_JSON, "timeout must not alter the response");
    let records = origin.wait_records(1).await;
    assert_eq!(records[0].header("X-Client-Probe"), Some("original"));

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(record.status, Some(200));
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "DIRECT");
    assert_eq!(record.scripts.len(), 1);
    assert_eq!(record.scripts[0].outcome, "timeout");
    let error = record.scripts[0].error.clone().expect("timeout error");
    assert!(
        error.contains("超时脚本") && error.contains("probe.js"),
        "{error}"
    );
    assert!(error.contains("1500 ms"), "{error}");
    assert!(record
        .notes
        .iter()
        .any(|note| note.contains("timeout") && note.contains("请求按原样继续")));
    let connection = harness.wait_connection("app.test.local").await;
    assert_eq!(connection.rule_label.as_deref(), Some("测试规则"));
    assert_eq!(connection.outbound_label.as_deref(), Some("DIRECT"));

    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn script_exception_leaves_request_and_egress_unchanged() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let module = module_script(
        "异常脚本",
        r#"var x = 1; throw new Error("probe failure");"#,
    );
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: Some((&module, true)),
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/json", "app.test.local", "X-Client-Probe: original\r\n"),
    )
    .await
    .expect("request still completes after script exception");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, ORIGINAL_JSON);
    let records = origin.wait_records(1).await;
    assert_eq!(records[0].header("X-Client-Probe"), Some("original"));

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(record.scripts.len(), 1);
    assert_eq!(record.scripts[0].outcome, "error");
    let error = record.scripts[0].error.clone().expect("error text");
    assert!(error.contains("probe failure"), "{error}");
    assert!(
        error.contains("异常脚本") && error.contains("probe.js"),
        "{error}"
    );
    assert_eq!(record.outbound_label, "DIRECT");
    assert!(record
        .notes
        .iter()
        .any(|note| note.contains("error") && note.contains("请求按原样继续")));

    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn script_oversized_output_is_rejected_and_request_unchanged() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let module = module_script(
        "超限脚本",
        r#"var s = "a"; while (s.length <= 262144) { s = s + s; } $done({ body: s });"#,
    );
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: Some((&module, true)),
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/json", "app.test.local", "X-Client-Probe: original\r\n"),
    )
    .await
    .expect("request still completes after oversized script output");
    let (head, body) = split_response(&raw);
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, ORIGINAL_JSON);
    let records = origin.wait_records(1).await;
    assert_eq!(records[0].header("X-Client-Probe"), Some("original"));
    assert!(records[0].body.is_empty());

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(record.scripts.len(), 1);
    assert_eq!(record.scripts[0].outcome, "rejected");
    let error = record.scripts[0].error.clone().expect("rejection text");
    assert!(error.contains("上限"), "{error}");
    assert!(record
        .notes
        .iter()
        .any(|note| note.contains("rejected") && note.contains("请求按原样继续")));

    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_request_body_skips_scripts_but_forwards_the_original() {
    let authority = origin_ca();
    let origin = TestOrigin::start(authority, "app.test.local", ORIGINAL_JSON).await;
    let module = module_script(
        "正文上限",
        r#"$done({ headers: Object.assign({}, $request.headers, { "X-Meshvia-Probe": "rewritten" }) });"#,
    );
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: Some((&module, true)),
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let payload = vec![b'z'; 300 * 1024];
    let head = format!(
        "POST /upload HTTP/1.1\r\nHost: app.test.local\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let mut request = head.into_bytes();
    request.extend_from_slice(&payload);
    let raw = send_through(harness.listen, "app.test.local", config, &request)
        .await
        .expect("oversized body request completes");
    let (response_head, body) = split_response(&raw);
    assert!(response_head.starts_with("HTTP/1.1 200"), "{response_head}");
    assert_eq!(body, ORIGINAL_JSON);
    let records = origin.wait_records(1).await;
    assert_eq!(records[0].method, "POST");
    assert_eq!(records[0].body.len(), payload.len());
    assert_eq!(records[0].header("X-Meshvia-Probe"), None);

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert_eq!(record.status, Some(200));
    assert!(
        record.scripts.is_empty(),
        "oversized body must skip scripts"
    );
    assert!(record
        .notes
        .iter()
        .any(|note| note.contains("正文超过") && note.contains("不参与改写")));
    assert_eq!(record.rule_label, "测试规则");
    assert_eq!(record.outbound_label, "DIRECT");

    harness.stop().await;
    origin.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_response_body_is_relayed_without_rewrite() {
    let authority = origin_ca();
    let big_body = "b".repeat(300 * 1024);
    let origin = TestOrigin::start(authority, "app.test.local", big_body.clone()).await;
    let module = r#"
#!name=响应改写
[MITM]
hostname = app.test.local
[Script]
http-response = $done({ body: "{\"rewritten\":true}" }); , resp.js
"#;
    let harness = Harness::start(HarnessOptions {
        origin: origin.addr,
        authorized: &["app.test.local"],
        module: Some((module, true)),
        rule_label: "测试规则",
        outbound_label: "DIRECT",
        fail_outbound: false,
    })
    .await;
    let config = harness.client_config(true, true, &[b"http/1.1"]);
    let raw = send_through(
        harness.listen,
        "app.test.local",
        config,
        &simple_get("/big", "app.test.local", ""),
    )
    .await
    .expect("oversized response completes");
    let (response_head, body) = split_response(&raw);
    assert!(response_head.starts_with("HTTP/1.1 200"), "{response_head}");
    assert_eq!(body.len(), big_body.len());
    assert_eq!(body, big_body);

    let captured = harness.wait_capture_async(1).await;
    let record = &captured[0];
    assert!(
        record.scripts.is_empty(),
        "oversized response must skip scripts"
    );
    assert!(record
        .notes
        .iter()
        .any(|note| note.contains("上游正文超过") && note.contains("未参与响应改写")));
    assert_eq!(record.outbound_label, "DIRECT");

    harness.stop().await;
    origin.shutdown().await;
}
