//! Regression tests for the M1 HTTP/MITM correctness fixes: real script
//! headers vs redacted capture, duplicate headers, Content-Length recompute,
//! chunked request/response handling, bounded no-length responses, revocation
//! of live sessions, and single-count upload accounting.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use meshvia_gateway::connections::{ConnectionTracker, NoProcessLookup};
use meshvia_gateway::https_debug::{
    build_response_head, redacted_placeholder, DebugCa, HttpsDebugSettings,
};
use meshvia_gateway::https_intercept::HttpsDebugRuntime;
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
use rustls::pki_types::pem::PemObject;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::client::TlsStream;
use tokio_util::sync::CancellationToken;

struct Authority {
    cert_pem: String,
    cert_der: rustls::pki_types::CertificateDer<'static>,
    key: KeyPair,
}

impl Authority {
    fn generate(cn: &str) -> Self {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, cn);
        name.push(DnType::OrganizationName, "MuxLayer Test");
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.use_authority_key_identifier_extension = true;
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2036, 1, 1);
        let certificate = params.self_signed(&key).unwrap();
        Self {
            cert_pem: certificate.pem(),
            cert_der: certificate.der().clone(),
            key,
        }
    }

    fn server_config(&self, host: &str) -> Arc<rustls::ServerConfig> {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec![host.to_owned()]).unwrap();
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
        let issuer = Issuer::from_ca_cert_der(&self.cert_der, &self.key).unwrap();
        let leaf = params.signed_by(&key, &issuer).unwrap();
        let chain = vec![leaf.der().clone(), self.cert_der.clone()];
        let private = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()),
        );
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, private)
            .unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(config)
    }
}

fn origin_ca() -> &'static Authority {
    static CA: OnceLock<Authority> = OnceLock::new();
    CA.get_or_init(|| {
        let authority = Authority::generate("MuxLayer Fix Test CA");
        let path =
            std::env::temp_dir().join(format!("muxlayer-fix-origin-ca-{}.pem", std::process::id()));
        std::fs::write(&path, &authority.cert_pem).unwrap();
        std::env::remove_var("SSL_CERT_DIR");
        std::env::set_var("SSL_CERT_FILE", &path);
        authority
    })
}

#[derive(Debug, Clone)]
struct Record {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Record {
    fn header_values(&self, name: &str) -> Vec<String> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .collect()
    }
}

#[derive(Clone)]
enum OriginReply {
    Json {
        body: String,
        extra_headers: Vec<(String, String)>,
    },
    Chunked {
        chunks: Vec<String>,
    },
    Eof {
        body: String,
    },
}

struct TestOrigin {
    addr: SocketAddr,
    records: Arc<Mutex<Vec<Record>>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl TestOrigin {
    async fn start(authority: &Authority, host: &str, reply: OriginReply) -> Self {
        let acceptor = tokio_rustls::TlsAcceptor::from(authority.server_config(host));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let records = Arc::new(Mutex::new(Vec::new()));
        let reply = Arc::new(Mutex::new(reply));
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let records_task = records.clone();
        let reply_task = reply.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let acceptor = acceptor.clone();
                        let records = records_task.clone();
                        let reply = reply_task.clone();
                        tokio::spawn(async move {
                            let Ok(tls) = acceptor.accept(stream).await else { return };
                            let (read_half, mut write_half) = tokio::io::split(tls);
                            let mut reader = BufReader::new(read_half);
                            // Read head.
                            let mut head = Vec::new();
                            let mut byte = [0u8; 1];
                            while !head.ends_with(b"\r\n\r\n") && head.len() < 64 * 1024 {
                                if reader.read_exact(&mut byte).await.is_err() { return; }
                                head.push(byte[0]);
                            }
                            let text = String::from_utf8_lossy(&head).into_owned();
                            let mut lines = text.split("\r\n");
                            let first = lines.next().unwrap_or("");
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("").to_owned();
                            let path = parts.next().unwrap_or("").to_owned();
                            let mut headers: Vec<(String, String)> = Vec::new();
                            for line in lines {
                                if line.is_empty() { break; }
                                if let Some((name, value)) = line.split_once(':') {
                                    headers.push((name.trim().to_owned(), value.trim().to_owned()));
                                }
                            }
                            let get = |name: &str| -> Option<String> {
                                headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
                            };
                            let mut body = Vec::new();
                            if get("Transfer-Encoding").is_some_and(|value| value.to_ascii_lowercase().contains("chunked")) {
                                loop {
                                    let mut line = Vec::new();
                                    loop {
                                        if reader.read_exact(&mut byte).await.is_err() { return; }
                                        line.push(byte[0]);
                                        if line.ends_with(b"\r\n") { break; }
                                    }
                                    let size_text = String::from_utf8_lossy(&line[..line.len().saturating_sub(2)]);
                                    let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
                                    if size == 0 {
                                        // consume trailing CRLF
                                        let _ = reader.read_exact(&mut [0u8; 2]).await;
                                        break;
                                    }
                                    let mut chunk = vec![0u8; size];
                                    if reader.read_exact(&mut chunk).await.is_err() { return; }
                                    body.extend_from_slice(&chunk);
                                    let _ = reader.read_exact(&mut [0u8; 2]).await;
                                }
                            } else if let Some(len) = get("Content-Length").and_then(|v| v.parse::<usize>().ok()) {
                                body.resize(len, 0);
                                if reader.read_exact(&mut body).await.is_err() { return; }
                            }
                            records.lock().unwrap().push(Record { method, path, headers, body });
                            let reply = reply.lock().unwrap().clone();
                            match reply {
                                OriginReply::Json { body, extra_headers } => {
                                    let mut headers = vec![
                                        ("Content-Type".to_owned(), "application/json".to_owned()),
                                        ("Content-Length".to_owned(), body.len().to_string()),
                                        ("Connection".to_owned(), "close".to_owned()),
                                    ];
                                    headers.extend(extra_headers);
                                    let head = build_response_head(200, "OK", &headers);
                                    let _ = write_half.write_all(&head).await;
                                    let _ = write_half.write_all(body.as_bytes()).await;
                                }
                                OriginReply::Chunked { chunks } => {
                                    let _ = write_half
                                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
                                        .await;
                                    for chunk in chunks {
                                        let _ = write_half
                                            .write_all(format!("{:x}\r\n{}\r\n", chunk.len(), chunk).as_bytes())
                                            .await;
                                    }
                                    let _ = write_half.write_all(b"0\r\n\r\n").await;
                                }
                                OriginReply::Eof { body } => {
                                    let _ = write_half
                                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n")
                                        .await;
                                    let _ = write_half.write_all(body.as_bytes()).await;
                                }
                            }
                            let _ = write_half.shutdown().await;
                        });
                    }
                }
            }
        });
        let _ = reply;
        Self {
            addr,
            records,
            cancel,
            task,
        }
    }

    fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }
}

impl Drop for TestOrigin {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

struct Router {
    connector: Arc<dyn InboundOutbound>,
}

#[async_trait::async_trait]
impl IngressRouter for Router {
    async fn route(&self, _target: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
        Ok(RouteDecision {
            rule: meshvia_gateway::connections::RuleRef {
                id: "r".to_owned(),
                label: "DOMAIN-SUFFIX app.test.local".to_owned(),
            },
            outbound: meshvia_gateway::connections::OutboundRef {
                id: "out".to_owned(),
                label: "测试出口".to_owned(),
                kind: "direct".to_owned(),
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
    rotate_origin: Arc<Mutex<SocketAddr>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn start(origin: SocketAddr, module: Option<&str>, host: &str) -> Self {
        let _ = origin_ca();
        let ca = Arc::new(DebugCa::generate().unwrap());
        let runtime = Arc::new(HttpsDebugRuntime::new(HttpsDebugSettings {
            enabled: true,
            authorized_hosts: vec![host.to_owned()],
            max_body_bytes: 64 * 1024,
            max_records: 512,
        }));
        runtime.install_ca(ca.clone());
        if let Some(text) = module {
            let manifest = parse_module(text).unwrap();
            let module = InstalledModule {
                id: "m-fix".to_owned(),
                name: manifest.name.clone(),
                enabled: true,
                manifest,
                approved_external: Vec::new(),
                imported_at_ms: 1,
                error: None,
            };
            let mut registry = ModuleRegistry::default();
            registry.upsert(module);
            runtime.replace_modules(registry).unwrap();
        }
        let rotate_origin = Arc::new(Mutex::new(origin));
        let connector: Arc<dyn InboundOutbound> = Arc::new(RotatingOutbound {
            id: OutboundId::parse("test-outbound").unwrap(),
            origin: rotate_origin.clone(),
        });
        let router = RouterSlot::new(Arc::new(Router { connector }));
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let server = InboundServer::bind_routed_with_debug(
            "127.0.0.1:0".parse().unwrap(),
            router,
            InboundLimits::default(),
            tracker.clone(),
            Some(runtime.clone()),
        )
        .await
        .unwrap();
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
            rotate_origin,
            cancel,
            task,
        }
    }

    async fn connect_tls(&self, host: &str) -> TlsStream<TcpStream> {
        let mut tcp = TcpStream::connect(self.listen).await.unwrap();
        let authority = format!("{host}:443");
        tcp.write_all(
            format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            tcp.read_exact(&mut byte).await.unwrap();
            head.push(byte[0]);
        }
        assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));
        let cert_der =
            rustls::pki_types::CertificateDer::pem_slice_iter(self.ca.cert_pem().as_bytes())
                .next()
                .unwrap()
                .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert_der).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        tokio::time::timeout(
            Duration::from_secs(3),
            connector.connect(
                rustls::pki_types::ServerName::try_from(host.to_owned()).unwrap(),
                tcp,
            ),
        )
        .await
        .unwrap()
        .unwrap()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

struct RotatingOutbound {
    id: OutboundId,
    origin: Arc<Mutex<SocketAddr>>,
}

#[async_trait::async_trait]
impl InboundOutbound for RotatingOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }
    async fn connect(&self, _target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        let origin = *self.origin.lock().unwrap();
        let stream = TcpStream::connect(origin).await.map_err(|error| {
            MeshError::with_context(ErrorCode::PlatformIo, format!("origin dial: {error}"))
        })?;
        Ok(Box::pin(stream))
    }
}

async fn read_response(
    stream: &mut TlsStream<TcpStream>,
) -> (String, Vec<(String, String)>, Vec<u8>) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 64 * 1024 {
        if stream.read_exact(&mut byte).await.is_err() {
            break;
        }
        head.push(byte[0]);
    }
    let head_text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head_text.split("\r\n");
    let status_line = lines.next().unwrap_or("").to_owned();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    let get = |name: &str| -> Option<String> {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    };
    let mut body = Vec::new();
    if get("Transfer-Encoding").is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        loop {
            let mut line = Vec::new();
            loop {
                if stream.read_exact(&mut byte).await.is_err() {
                    return (status_line, headers, body);
                }
                line.push(byte[0]);
                if line.ends_with(b"\r\n") {
                    break;
                }
            }
            let size_text = String::from_utf8_lossy(&line[..line.len() - 2]);
            let size = usize::from_str_radix(size_text.trim(), 16).unwrap_or(0);
            if size == 0 {
                let _ = stream.read_exact(&mut [0u8; 2]).await;
                break;
            }
            let mut chunk = vec![0u8; size];
            stream.read_exact(&mut chunk).await.unwrap();
            body.extend_from_slice(&chunk);
            let _ = stream.read_exact(&mut [0u8; 2]).await;
        }
    } else if let Some(len) = get("Content-Length").and_then(|v| v.parse::<usize>().ok()) {
        body.resize(len, 0);
        let _ = stream.read_exact(&mut body).await;
    } else {
        // No length: read until close.
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        body = rest;
    }
    (status_line, headers, body)
}

const HOST: &str = "app.test.local";

#[tokio::test]
async fn scripts_get_real_headers_capture_redacts_and_duplicate_headers_survive() {
    let origin = TestOrigin::start(
        origin_ca(),
        HOST,
        OriginReply::Json {
            body: r#"{"ok":true}"#.to_owned(),
            extra_headers: vec![
                ("Set-Cookie".to_owned(), "a=1; Path=/".to_owned()),
                ("Set-Cookie".to_owned(), "b=2; HttpOnly".to_owned()),
                ("X-Origin".to_owned(), "yes".to_owned()),
            ],
        },
    )
    .await;
    let module = r#"
#!name=真实头与重复头验证
[MITM]
hostname = app.test.local
[Script]
http-request = if ($request.headers["Authorization"] === "Bearer real-secret") { var h = Object.assign({}, $request.headers); h["X-Probe"] = "seen-real"; $done({ headers: h }); } else { $done({ headers: Object.assign({}, $request.headers, { "X-Probe": "redacted" }) }); }, req.js
http-response = var h = Object.assign({}, $response.headers); h["X-Added"] = "1"; $done({ headers: h }); , resp.js
"#;
    let harness = Harness::start(origin.addr, Some(module), HOST).await;
    let mut tls = harness.connect_tls(HOST).await;
    tls.write_all(
        format!(
            "GET /data HTTP/1.1\r\nHost: {HOST}\r\nAuthorization: Bearer real-secret\r\nConnection: keep-alive\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let (status, headers, body) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    assert_eq!(body, br#"{"ok":true}"#);
    let cookies: Vec<String> = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("Set-Cookie"))
        .map(|(_, value)| value.clone())
        .collect();
    assert_eq!(
        cookies,
        vec!["a=1; Path=/".to_owned(), "b=2; HttpOnly".to_owned()]
    );
    assert!(headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("X-Added") && value == "1"));
    assert!(headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("X-Origin") && value == "yes"));

    // Origin received the real Authorization and the script saw it as real.
    let records = origin.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].method, "GET");
    assert_eq!(
        records[0].header_values("Authorization"),
        vec!["Bearer real-secret".to_owned()]
    );
    assert_eq!(
        records[0].header_values("X-Probe"),
        vec!["seen-real".to_owned()]
    );

    // Capture is redacted regardless of what the scripts saw.
    let captured = harness.runtime.requests();
    assert_eq!(captured.len(), 1);
    let auth = captured[0]
        .request_headers
        .iter()
        .find(|pair| pair.name.eq_ignore_ascii_case("Authorization"))
        .unwrap();
    assert_eq!(auth.value, redacted_placeholder());
    assert_eq!(
        captured[0]
            .response_headers
            .iter()
            .filter(|pair| pair.name.eq_ignore_ascii_case("Set-Cookie"))
            .count(),
        2
    );
    let serialized = serde_json::to_string(&captured).unwrap();
    assert!(!serialized.contains("real-secret"));
}

#[tokio::test]
async fn request_body_rewrite_recomputes_content_length_and_chunked_requests_stay_in_sync() {
    let origin = TestOrigin::start(
        origin_ca(),
        HOST,
        OriginReply::Json {
            body: r#"{"ok":true}"#.to_owned(),
            extra_headers: Vec::new(),
        },
    )
    .await;
    let module = r#"
#!name=请求正文改写
[MITM]
hostname = app.test.local
[Script]
http-request = var b = $request.body || ""; if (b.indexOf("original") >= 0) { $done({ body: JSON.stringify({ rewritten: true, length: 22 }) }); } else if (b.indexOf("chunk") >= 0) { $done({ body: b.replace("chunk", "CHUNK") }); } else { $done({}); }, req.js
"#;
    let harness = Harness::start(origin.addr, Some(module), HOST).await;
    let mut tls = harness.connect_tls(HOST).await;

    // 1. Content-Length request rewritten by script → length recomputed.
    let body1 = "this is the original body content";
    tls.write_all(
        format!(
            "POST /first HTTP/1.1\r\nHost: {HOST}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
            body1.len(),
            body1
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let (status, headers, _) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    assert!(headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("Connection")
            && value.eq_ignore_ascii_case("keep-alive")));

    // 2. Chunked request on the same TLS connection is decoded, rewritten,
    //    forwarded with a correct Content-Length and leaves no stray bytes.
    tls.write_all(
        format!(
            "POST /second HTTP/1.1\r\nHost: {HOST}\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n5\r\nchunk\r\n6\r\n body!\r\n0\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let (status, _, _) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");

    // 3. A third request proves framing stayed in sync.
    tls.write_all(
        format!("GET /third HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let (status, _, _) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");

    let records = origin.records();
    assert_eq!(records.len(), 3, "{records:?}");
    // First record has the rewritten body and matching Content-Length.
    assert_eq!(records[0].path, "/first");
    assert_eq!(
        String::from_utf8_lossy(&records[0].body),
        r#"{"rewritten":true,"length":22}"#
    );
    assert_eq!(
        records[0].header_values("Content-Length"),
        vec![records[0].body.len().to_string()]
    );
    assert!(records[0].header_values("Transfer-Encoding").is_empty());
    // Second record: chunked decoded into body, rewritten, Content-Length set.
    assert_eq!(records[1].path, "/second");
    assert_eq!(String::from_utf8_lossy(&records[1].body), "CHUNK body!");
    assert_eq!(
        records[1].header_values("Content-Length"),
        vec![records[1].body.len().to_string()]
    );
    assert!(records[1].header_values("Transfer-Encoding").is_empty());
    // Third request survived the connection reuse.
    assert_eq!(records[2].path, "/third");
}

#[tokio::test]
async fn chunked_and_no_length_responses_are_decoded_bounded_and_rewritable() {
    let origin = TestOrigin::start(
        origin_ca(),
        HOST,
        OriginReply::Chunked {
            chunks: vec![
                r#"{"part":"#.to_owned(),
                r#""chunked","value":1}"#.to_owned(),
            ],
        },
    )
    .await;
    let module = r#"
#!name=chunked响应改写
[MITM]
hostname = app.test.local
[Script]
http-response = var b = JSON.parse($response.body); b.value = 42; b.rewritten = true; $done({ body: JSON.stringify(b) }); , resp.js
"#;
    let harness = Harness::start(origin.addr, Some(module), HOST).await;
    let mut tls = harness.connect_tls(HOST).await;
    tls.write_all(
        format!("GET /chunked HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let (status, headers, body) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    assert!(headers
        .iter()
        .all(|(name, _)| !name.eq_ignore_ascii_case("Transfer-Encoding")));
    assert_eq!(
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("Content-Length"))
            .unwrap()
            .1,
        body.len().to_string()
    );
    assert_eq!(
        String::from_utf8_lossy(&body),
        r#"{"part":"chunked","value":42,"rewritten":true}"#
    );
    drop(tls);

    // No Content-Length response (EOF framed) is bounded and rewritten too.
    let eof_origin = TestOrigin::start(
        origin_ca(),
        HOST,
        OriginReply::Eof {
            body: r#"{"mode":"eof","value":7}"#.to_owned(),
        },
    )
    .await;
    *harness.rotate_origin.lock().unwrap() = eof_origin.addr;
    let mut tls = harness.connect_tls(HOST).await;
    tls.write_all(
        format!("GET /eof HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let (status, headers, body) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    assert_eq!(
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("Content-Length"))
            .unwrap()
            .1,
        body.len().to_string()
    );
    assert_eq!(
        String::from_utf8_lossy(&body),
        r#"{"mode":"eof","value":42,"rewritten":true}"#
    );
}

#[tokio::test]
async fn disabling_mitm_closes_live_decrypted_sessions_and_future_requests() {
    let origin = TestOrigin::start(
        origin_ca(),
        HOST,
        OriginReply::Json {
            body: r#"{"ok":true}"#.to_owned(),
            extra_headers: Vec::new(),
        },
    )
    .await;
    let harness = Harness::start(origin.addr, None, HOST).await;
    let mut tls = harness.connect_tls(HOST).await;
    tls.write_all(
        format!("GET /one HTTP/1.1\r\nHost: {HOST}\r\nConnection: keep-alive\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let (status, _, _) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"));
    // The tunnel stays open between requests, waiting for the next request.
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(harness.runtime.active_session_count(), 1);
    assert_eq!(harness.runtime.requests().len(), 1);

    // Disable debugging while the TLS session is live.
    harness
        .runtime
        .set_settings(HttpsDebugSettings {
            enabled: false,
            authorized_hosts: vec![HOST.to_owned()],
            max_body_bytes: 64 * 1024,
            max_records: 512,
        })
        .unwrap();
    assert_eq!(harness.runtime.active_session_count(), 0);
    assert!(
        harness.runtime.requests().is_empty(),
        "disable clears capture"
    );
    // The live TLS connection is closed (shutdown / EOF), not kept decrypting.
    let mut probe = [0u8; 16];
    let outcome = tokio::time::timeout(Duration::from_secs(2), tls.read(&mut probe)).await;
    assert!(
        matches!(outcome, Ok(Ok(0)) | Ok(Err(_))),
        "live session must end after disabling MITM: {outcome:?}"
    );
    // Origin never saw a second request.
    assert_eq!(origin.records().len(), 1);
}

#[tokio::test]
async fn mitm_upload_bytes_are_counted_once() {
    let origin = TestOrigin::start(
        origin_ca(),
        HOST,
        OriginReply::Json {
            body: r#"{"ok":true}"#.to_owned(),
            extra_headers: Vec::new(),
        },
    )
    .await;
    let harness = Harness::start(origin.addr, None, HOST).await;
    let mut tls = harness.connect_tls(HOST).await;
    let body = vec![b'x'; 64 * 1024];
    tls.write_all(
        format!(
            "POST /upload HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    tls.write_all(&body).await.unwrap();
    let (status, _, _) = read_response(&mut tls).await;
    assert!(status.starts_with("HTTP/1.1 200"));
    drop(tls);
    // Wait for the connection record to finish.
    let mut view = None;
    for _ in 0..80 {
        let snapshot = harness.tracker.snapshot();
        if let Some(connection) = snapshot
            .connections
            .iter()
            .find(|c| c.ended_at_ms.is_some())
        {
            view = Some(connection.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let view = view.expect("connection record");
    let upload = view.upload_bytes;
    assert!(
        upload >= body.len() as u64,
        "upload must include the body: {upload}"
    );
    assert!(
        upload < body.len() as u64 + 4096,
        "mitm request body must not be counted twice: {upload}"
    );
    assert!(view.download_bytes >= 11);
}
