//! Explicit, opt-in HTTPS debugging for the loopback proxy ingress.
//!
//! The whole feature is off by default and, when on, only decrypts **exact**
//! hostnames the user authorized. Every other connection keeps the existing
//! rule/outbound path as a blind tunnel and produces no capture record.
//!
//! The debug CA private key lives in the platform secret store; only its public
//! certificate is serialized into a configuration file or a UI payload.
//!
//! Upstream TLS is always verified against the platform trust anchors. A
//! connection we cannot verify (pinned certificate, untrusted chain, a protocol
//! we do not speak) is reported as such and is never rewritten. We never
//! disable verification to make a test pass.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use meshvia_types::{ErrorCode, MeshError};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PublicKeyData,
};
use rustls::pki_types::pem::PemObject;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use zeroize::Zeroizing;

/// Largest HTTP head we buffer before giving up on parsing.
pub const MAX_HTTP_HEAD: usize = 32 * 1024;
/// Default cap for a captured body. Bodies are kept in memory only.
pub const DEFAULT_MAX_BODY: usize = 256 * 1024;
/// Capture ring size. Older exchanges are dropped, never written to disk.
pub const MAX_CAPTURED_REQUESTS: usize = 512;

const REDACTED: &str = "<已脱敏>";

/// Headers whose values must never reach the UI or an event payload.
const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "x-auth-token",
    "x-csrf-token",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpsDebugSettings {
    pub enabled: bool,
    /// Exact hostnames only. A suffix or wildcard is rejected on purpose so a
    /// module can never widen the interception scope by itself.
    #[serde(default)]
    pub authorized_hosts: Vec<String>,
    #[serde(default = "default_max_body")]
    pub max_body_bytes: usize,
    /// Capture ring capacity configured by the user (1..=4096).
    #[serde(default = "default_max_records")]
    pub max_records: usize,
}

fn default_max_body() -> usize {
    DEFAULT_MAX_BODY
}

fn default_max_records() -> usize {
    MAX_CAPTURED_REQUESTS
}

impl Default for HttpsDebugSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            authorized_hosts: Vec::new(),
            max_body_bytes: DEFAULT_MAX_BODY,
            max_records: MAX_CAPTURED_REQUESTS,
        }
    }
}

impl HttpsDebugSettings {
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.authorized_hosts.len() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "HTTPS 调试最多授权 64 个测试域名",
            ));
        }
        for host in &self.authorized_hosts {
            validate_exact_host(host)?;
        }
        if self.max_body_bytes == 0 || self.max_body_bytes > 4 * 1024 * 1024 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "抓包正文上限必须在 1 字节到 4 MiB 之间",
            ));
        }
        if self.max_records == 0 || self.max_records > 4096 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "抓包记录上限必须在 1 到 4096 之间",
            ));
        }
        Ok(())
    }

    /// Interception is a two-key operation: the feature must be on *and* the
    /// exact host must be listed.
    pub fn authorizes(&self, host: &str) -> bool {
        self.enabled && self.authorized_hosts.iter().any(|entry| entry == host)
    }
}

pub fn validate_exact_host(host: &str) -> Result<(), MeshError> {
    let host = host.trim();
    if host.is_empty() || host.len() > 253 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "调试域名长度必须在 1..=253 之间",
        ));
    }
    if host.starts_with('*') || host.starts_with('.') || host.contains('*') {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "调试域名必须精确匹配，不支持通配符",
        ));
    }
    if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "调试域名不能包含空白或控制字符",
        ));
    }
    Ok(())
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn fingerprint(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    digest
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Extract the certificate's SubjectPublicKeyInfo so a persisted private key
/// can be checked against the persisted certificate.
fn ca_public_key_info(cert: &rustls::pki_types::CertificateDer<'_>) -> Result<Vec<u8>, MeshError> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref()).map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "调试 CA 证书无法解析；请移除后重新生成",
        )
    })?;
    Ok(parsed.tbs_certificate.subject_pki.raw.to_vec())
}

/// The local debugging CA. The private key is kept in memory only; persistence
/// goes through the platform secret store.
pub struct DebugCa {
    cert_pem: String,
    cert_der: rustls::pki_types::CertificateDer<'static>,
    key: KeyPair,
    fingerprint: String,
    created_at_ms: u64,
}

impl std::fmt::Debug for DebugCa {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DebugCa")
            .field("fingerprint", &self.fingerprint)
            .field("private_key", &"<redacted>")
            .finish()
    }
}

impl DebugCa {
    pub fn generate() -> Result<Self, MeshError> {
        let key = KeyPair::generate().map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("generating the debug CA key failed: {error}"),
            )
        })?;
        let mut params = CertificateParams::new(Vec::new()).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("building CA parameters failed: {error}"),
            )
        })?;
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, "MeshVia 本地调试 CA");
        name.push(DnType::OrganizationName, "MeshVia");
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.use_authority_key_identifier_extension = true;
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2036, 1, 1);
        let certificate = params.self_signed(&key).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("signing the debug CA failed: {error}"),
            )
        })?;
        let der = certificate.der().clone();
        Ok(Self {
            cert_pem: certificate.pem(),
            fingerprint: fingerprint(der.as_ref()),
            cert_der: der,
            key,
            created_at_ms: now_ms(),
        })
    }

    /// Reload a CA persisted by the platform secret store. A key that does not
    /// match the certificate is rejected instead of being used.
    pub fn load(cert_pem: &str, key_pem: &str) -> Result<Self, MeshError> {
        let key = KeyPair::from_pem(key_pem).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "调试 CA 私钥无法解析；请移除后重新生成",
            )
        })?;
        let cert_der = rustls::pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes())
            .next()
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "调试 CA 证书无法解析；请移除后重新生成",
                )
            })?
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "调试 CA 证书无法解析；请移除后重新生成",
                )
            })?
            .into_owned();
        // Validate that the certificate really is a CA before trusting it as an
        // issuer; the SPKI comparison below catches a mismatched key.
        let _issuer = Issuer::from_ca_cert_der(&cert_der, &key).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "调试 CA 证书与私钥不匹配；请移除后重新生成",
            )
        })?;
        // `Issuer::from_ca_cert_der` only reads the subject DN, so it cannot
        // detect a mismatched key. Compare the certificate SPKI with the
        // private key's public half instead; otherwise a stale key would be
        // used to sign leaves and every browser would reject them.
        let expected = ca_public_key_info(&cert_der)?;
        if expected != key.subject_public_key_info() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "调试 CA 证书与私钥不匹配；请移除后重新生成",
            ));
        }
        Ok(Self {
            cert_pem: cert_pem.to_owned(),
            fingerprint: fingerprint(cert_der.as_ref()),
            cert_der,
            key,
            created_at_ms: now_ms(),
        })
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// The private key is only handed to the platform secret store.
    pub fn key_pem(&self) -> Zeroizing<String> {
        Zeroizing::new(self.key.serialize_pem())
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    /// Issue a leaf certificate for exactly one host.
    pub fn leaf(&self, host: &str) -> Result<Arc<rustls::ServerConfig>, MeshError> {
        let key = KeyPair::generate().map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("generating a leaf key failed: {error}"),
            )
        })?;
        let mut params = CertificateParams::new(vec![host.to_owned()]).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("building leaf parameters failed: {error}"),
            )
        })?;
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
        let issuer = Issuer::from_ca_cert_der(&self.cert_der, &self.key).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("loading the debug CA issuer failed: {error}"),
            )
        })?;
        let leaf = params.signed_by(&key, &issuer).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("signing a leaf certificate failed: {error}"),
            )
        })?;
        let chain = vec![leaf.der().clone(), self.cert_der.clone()];
        let private = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()),
        );
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?
            .with_no_client_auth()
            .with_single_cert(chain, private)
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InternalError,
                    format!("building the interception TLS config failed: {error}"),
                )
            })?;
        // First version speaks HTTP/1.1 only. Advertising anything else would
        // promise a protocol this build does not implement.
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

/// Per-host leaf configuration cache. Leaves are a pure function of the CA and
/// the host, so caching avoids generating a key pair per request.
#[derive(Default)]
pub struct LeafCache {
    entries: Mutex<std::collections::HashMap<String, Arc<rustls::ServerConfig>>>,
}

impl LeafCache {
    pub fn get(&self, ca: &DebugCa, host: &str) -> Result<Arc<rustls::ServerConfig>, MeshError> {
        if let Some(found) = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(host)
            .cloned()
        {
            return Ok(found);
        }
        let built = ca.leaf(host)?;
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(host.to_owned(), built.clone());
        Ok(built)
    }

    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

/// Upstream TLS always verifies. This builder has no "dangerous" escape hatch
/// on purpose: a host we cannot verify is reported, never rewritten.
pub fn upstream_tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let mut roots = rustls::RootCertStore::empty();
            let native = rustls_native_certs::load_native_certs();
            for cert in native.certs {
                let _ = roots.add(cert);
            }
            let mut config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("safe default protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Arc::new(config)
        })
        .clone()
}

#[derive(Debug, Clone, Serialize)]
pub struct HeaderPair {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScriptRunView {
    pub module: String,
    pub script: String,
    pub stage: String,
    pub outcome: String,
    pub duration_ms: u64,
    pub changed: Vec<String>,
    pub notes: Vec<String>,
    pub unsupported: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HttpRequestView {
    pub id: u64,
    pub connection_id: u64,
    pub method: String,
    pub url: String,
    pub host: String,
    pub status: Option<u16>,
    pub duration_ms: u64,
    pub started_at_ms: u64,
    pub rule_label: String,
    pub outbound_label: String,
    pub modules: Vec<String>,
    pub request_headers: Vec<HeaderPair>,
    pub response_headers: Vec<HeaderPair>,
    pub request_body: Option<String>,
    pub response_body: Option<String>,
    pub request_body_truncated: bool,
    pub body_redacted: bool,
    pub notes: Vec<String>,
    pub scripts: Vec<ScriptRunView>,
    pub failure: Option<String>,
    /// Structured failure classification for the UI: `client_rejected_ca`,
    /// `upstream_tls_verification`, `protocol_unsupported`, ...
    pub failure_kind: Option<String>,
}

#[derive(Debug, Clone)]
struct Exchange {
    id: u64,
    capture_epoch: u64,
    connection_id: u64,
    method: String,
    url: String,
    host: String,
    status: Option<u16>,
    started_at_ms: u64,
    duration_ms: u64,
    rule_label: String,
    outbound_label: String,
    modules: Vec<String>,
    request_headers: Vec<HeaderPair>,
    response_headers: Vec<HeaderPair>,
    request_body: Option<String>,
    response_body: Option<String>,
    request_body_truncated: bool,
    body_redacted: bool,
    notes: Vec<String>,
    scripts: Vec<ScriptRunView>,
    failure: Option<String>,
    failure_kind: Option<String>,
}

impl Exchange {
    fn view(&self) -> HttpRequestView {
        HttpRequestView {
            id: self.id,
            connection_id: self.connection_id,
            method: self.method.clone(),
            url: self.url.clone(),
            host: self.host.clone(),
            status: self.status,
            duration_ms: self.duration_ms,
            started_at_ms: self.started_at_ms,
            rule_label: self.rule_label.clone(),
            outbound_label: self.outbound_label.clone(),
            modules: self.modules.clone(),
            request_headers: self.request_headers.clone(),
            response_headers: self.response_headers.clone(),
            request_body: self.request_body.clone(),
            response_body: self.response_body.clone(),
            request_body_truncated: self.request_body_truncated,
            body_redacted: self.body_redacted,
            notes: self.notes.clone(),
            scripts: self.scripts.clone(),
            failure: self.failure.clone(),
            failure_kind: self.failure_kind.clone(),
        }
    }
}

/// In-memory capture ring. Nothing here is written to disk, and closing
/// debugging clears it.
pub struct CaptureStore {
    next_id: AtomicU64,
    epoch: AtomicU64,
    entries: Mutex<VecDeque<Exchange>>,
    dropped: AtomicU64,
    capacity: AtomicU64,
}

impl Default for CaptureStore {
    fn default() -> Self {
        Self {
            next_id: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            entries: Mutex::new(VecDeque::new()),
            dropped: AtomicU64::new(0),
            capacity: AtomicU64::new(MAX_CAPTURED_REQUESTS as u64),
        }
    }
}

impl CaptureStore {
    pub fn set_capacity(&self, capacity: usize) {
        let capacity = capacity.clamp(1, 4096) as u64;
        self.capacity.store(capacity, Ordering::SeqCst);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while entries.len() > capacity as usize {
            entries.pop_front();
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn begin(
        &self,
        connection_id: u64,
        method: &str,
        url: &str,
        host: &str,
        rule_label: &str,
        outbound_label: &str,
    ) -> ExchangeBuilder<'_> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        ExchangeBuilder {
            store: self,
            exchange: Exchange {
                id,
                capture_epoch: self.epoch.load(Ordering::SeqCst),
                connection_id,
                method: method.to_owned(),
                url: url.to_owned(),
                host: host.to_owned(),
                status: None,
                started_at_ms: now_ms(),
                duration_ms: 0,
                rule_label: rule_label.to_owned(),
                outbound_label: outbound_label.to_owned(),
                modules: Vec::new(),
                request_headers: Vec::new(),
                response_headers: Vec::new(),
                request_body: None,
                response_body: None,
                request_body_truncated: false,
                body_redacted: false,
                notes: Vec::new(),
                scripts: Vec::new(),
                failure: None,
                failure_kind: None,
            },
        }
    }

    pub fn snapshot(&self) -> Vec<HttpRequestView> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .rev()
            .map(Exchange::view)
            .collect()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn clear(&self) {
        // Advancing the epoch makes in-flight exchanges started before this
        // clear finish without refilling the cleared capture.
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    pub fn count(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    fn push(&self, exchange: Exchange) {
        if exchange.capture_epoch != self.epoch.load(Ordering::SeqCst) {
            // The capture was cleared while this request was in flight.
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let capacity = self.capacity.load(Ordering::SeqCst).clamp(1, 4096) as usize;
        if entries.len() >= capacity {
            entries.pop_front();
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        entries.push_back(exchange);
    }
}

pub struct ExchangeBuilder<'a> {
    store: &'a CaptureStore,
    exchange: Exchange,
}

impl ExchangeBuilder<'_> {
    pub fn request_headers(mut self, headers: &[(String, String)]) -> Self {
        self.exchange.request_headers = redact_headers(headers);
        self
    }

    pub fn response_headers(mut self, headers: &[(String, String)]) -> Self {
        self.exchange.response_headers = redact_headers(headers);
        self
    }

    pub fn status(mut self, status: u16) -> Self {
        self.exchange.status = Some(status);
        self
    }

    pub fn request_body(mut self, body: Option<String>, truncated: bool, redacted: bool) -> Self {
        self.exchange.request_body = body;
        self.exchange.request_body_truncated = truncated;
        self.exchange.body_redacted = redacted;
        self
    }

    pub fn response_body(mut self, body: Option<String>) -> Self {
        self.exchange.response_body = body;
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.exchange.notes.push(note.into());
        self
    }

    pub fn script(mut self, run: ScriptRunView) -> Self {
        if !self.exchange.modules.contains(&run.module) {
            self.exchange.modules.push(run.module.clone());
        }
        self.exchange.scripts.push(run);
        self
    }

    pub fn failure(mut self, failure: impl Into<String>) -> Self {
        self.exchange.failure = Some(failure.into());
        self
    }

    pub fn failure_kind(mut self, kind: impl Into<String>) -> Self {
        self.exchange.failure_kind = Some(kind.into());
        self
    }

    pub fn finish(mut self) {
        self.exchange.duration_ms = now_ms().saturating_sub(self.exchange.started_at_ms);
        self.store.push(self.exchange);
    }
}

/// Mask sensitive header values while keeping the header visible, so the UI
/// can show *that* an Authorization header was present without leaking it.
pub fn redact_headers(headers: &[(String, String)]) -> Vec<HeaderPair> {
    headers
        .iter()
        .map(|(name, value)| {
            let lowered = name.to_ascii_lowercase();
            if SENSITIVE_HEADERS.contains(&lowered.as_str()) {
                HeaderPair {
                    name: name.clone(),
                    value: REDACTED.to_owned(),
                }
            } else {
                HeaderPair {
                    name: name.clone(),
                    value: value.clone(),
                }
            }
        })
        .collect()
}

pub fn redacted_placeholder() -> &'static str {
    REDACTED
}

/// Header names the UI masks. Exposed so the frontend and the capture store
/// cannot drift apart on which fields count as sensitive.
pub fn sensitive_header_names() -> &'static [&'static str] {
    SENSITIVE_HEADERS
}

#[derive(Debug, Clone)]
pub struct RequestHead {
    pub method: String,
    pub uri: String,
    pub version: String,
    pub headers: Vec<(String, String)>,
}

impl RequestHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct ResponseHead {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
}

impl ResponseHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Reads one HTTP head (through CRLFCRLF) from a buffered stream with a hard
/// cap. Body bytes stay in the `BufReader` for the body reader.
pub async fn read_head<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    max: usize,
) -> Result<Vec<u8>, MeshError> {
    let mut head = Vec::with_capacity(512);
    loop {
        let mut line = Vec::new();
        let read = reader.read_until(b'\n', &mut line).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading an HTTP head failed: {error}"),
            )
        })?;
        if read == 0 {
            return Err(MeshError::with_context(
                ErrorCode::PlatformClosed,
                "peer closed before sending a complete HTTP head",
            ));
        }
        head.extend_from_slice(&line);
        if head.len() > max {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                format!("HTTP 头超过 {max} 字节上限"),
            ));
        }
        if line == b"\r\n" || line == b"\n" {
            return Ok(head);
        }
    }
}

pub fn parse_request_head(head: &[u8]) -> Result<RequestHead, MeshError> {
    let text = std::str::from_utf8(head).map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidFrame, "HTTP 请求头不是有效 UTF-8")
    })?;
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or_default();
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let uri = parts.next().unwrap_or_default().to_owned();
    let version = parts.next().unwrap_or_default().to_owned();
    if method.is_empty() || uri.is_empty() || !version.starts_with("HTTP/1.") {
        return Err(MeshError::with_context(
            ErrorCode::InvalidFrame,
            "HTTP 请求行无法解析",
        ));
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    Ok(RequestHead {
        method,
        uri,
        version,
        headers,
    })
}

pub fn parse_response_head(head: &[u8]) -> Result<ResponseHead, MeshError> {
    let text = std::str::from_utf8(head).map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidFrame, "HTTP 响应头不是有效 UTF-8")
    })?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default().to_owned();
    let status = parts
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| MeshError::with_context(ErrorCode::InvalidFrame, "HTTP 状态行无法解析"))?;
    let reason = parts.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    Ok(ResponseHead {
        version,
        status,
        reason,
        headers,
    })
}

/// Body framing rules we honor. Anything else (chunked, unknown length) is
/// streamed through without rewriting and reported as such.
pub fn content_length(headers: &[(String, String)]) -> Option<usize> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
}

pub fn is_chunked(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    })
}

pub fn wants_close(headers: &[(String, String)], version: &str) -> bool {
    let connection = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("connection"))
        .map(|(_, value)| value.to_ascii_lowercase());
    match connection.as_deref() {
        Some(value) if value.contains("close") => true,
        Some(value) if value.contains("keep-alive") => false,
        _ => version.eq_ignore_ascii_case("HTTP/1.0"),
    }
}

/// Serializes a request head from parsed parts, preserving header order.
pub fn build_request_head(
    method: &str,
    uri: &str,
    version: &str,
    headers: &[(String, String)],
) -> Vec<u8> {
    let mut head = Vec::with_capacity(256);
    head.extend_from_slice(format!("{method} {uri} {version}\r\n").as_bytes());
    for (name, value) in headers {
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(value.as_bytes());
        head.extend_from_slice(b"\r\n");
    }
    head.extend_from_slice(b"\r\n");
    head
}

pub fn build_response_head(status: u16, reason: &str, headers: &[(String, String)]) -> Vec<u8> {
    let mut head = Vec::with_capacity(256);
    head.extend_from_slice(format!("HTTP/1.1 {status} {reason}\r\n").as_bytes());
    for (name, value) in headers {
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(value.as_bytes());
        head.extend_from_slice(b"\r\n");
    }
    head.extend_from_slice(b"\r\n");
    head
}

pub fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Some(entry) = headers
        .iter_mut()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        entry.1 = value.to_owned();
    } else {
        headers.push((name.to_owned(), value.to_owned()));
    }
}

pub fn remove_header(headers: &mut Vec<(String, String)>, name: &str) {
    headers.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
}

pub fn body_preview(bytes: &[u8], cap: usize) -> (Option<String>, bool) {
    if bytes.is_empty() {
        return (None, false);
    }
    let truncated = bytes.len() > cap;
    let slice = &bytes[..bytes.len().min(cap)];
    match std::str::from_utf8(slice) {
        Ok(text) => (Some(text.to_owned()), truncated),
        Err(_) => (
            Some(format!("<二进制正文 {} 字节>", bytes.len())),
            truncated,
        ),
    }
}

/// Metadata shown in the proxy tab. It exposes only public facts: the
/// fingerprint, the authorized hosts, and how many exchanges are buffered.
#[derive(Debug, Clone, Serialize)]
pub struct HttpsDebugView {
    pub settings: HttpsDebugSettings,
    pub ca_present: bool,
    pub ca_fingerprint: Option<String>,
    pub ca_created_at_ms: Option<u64>,
    pub ca_cert_pem: Option<String>,
    pub captured_requests: usize,
    pub dropped_requests: u64,
    pub limitations: Vec<String>,
}

pub fn limitations() -> Vec<String> {
    vec![
        "首版只解密精确授权的测试域名；其他连接保持原规则直通，不产生解密记录。".to_owned(),
        "只支持 HTTP/1.1；ALPN 只声明 http/1.1，HTTP/2 与 HTTP/3 不参与解密。".to_owned(),
        "上游证书始终按系统信任库验证；证书固定或不信任的连接会报错并保持未改写。".to_owned(),
        "chunked 或超过正文上限的报文按原样透传，不参与脚本改写。".to_owned(),
        "抓包正文只存在内存，关闭调试或退出应用即丢弃。".to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn wildcard_hosts_are_rejected() {
        assert!(validate_exact_host("*.example.com").is_err());
        assert!(validate_exact_host(".example.com").is_err());
        assert!(validate_exact_host("example.com").is_ok());
    }

    #[test]
    fn interception_needs_both_switch_and_host() {
        let mut settings = HttpsDebugSettings {
            enabled: false,
            authorized_hosts: vec!["test.local".to_owned()],
            max_body_bytes: 1024,
            max_records: MAX_CAPTURED_REQUESTS,
        };
        assert!(!settings.authorizes("test.local"));
        settings.enabled = true;
        assert!(settings.authorizes("test.local"));
        assert!(!settings.authorizes("other.local"));
        assert!(!settings.authorizes("sub.test.local"));
    }

    #[test]
    fn sensitive_headers_are_masked() {
        let headers = vec![
            ("Authorization".to_owned(), "Bearer secret".to_owned()),
            ("Cookie".to_owned(), "session=1".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let redacted = redact_headers(&headers);
        assert_eq!(redacted[0].value, REDACTED);
        assert_eq!(redacted[1].value, REDACTED);
        assert_eq!(redacted[2].value, "application/json");
    }

    #[test]
    fn ca_generates_a_matching_leaf() {
        let ca = DebugCa::generate().unwrap();
        assert!(ca.cert_pem().contains("BEGIN CERTIFICATE"));
        assert!(!ca.key_pem().is_empty());
        let leaf = ca.leaf("app.test.local").unwrap();
        assert_eq!(leaf.alpn_protocols, vec![b"http/1.1".to_vec()]);
        let reloaded = DebugCa::load(ca.cert_pem(), &ca.key_pem()).unwrap();
        assert_eq!(reloaded.fingerprint(), ca.fingerprint());
    }

    #[test]
    fn reload_rejects_a_mismatched_key() {
        let first = DebugCa::generate().unwrap();
        let second = DebugCa::generate().unwrap();
        assert!(DebugCa::load(first.cert_pem(), &second.key_pem()).is_err());
    }

    #[test]
    fn request_head_round_trips() {
        let head = build_request_head(
            "GET",
            "/api/v1",
            "HTTP/1.1",
            &[("Host".to_owned(), "app.test.local".to_owned())],
        );
        let parsed = parse_request_head(&head).unwrap();
        assert_eq!(parsed.method, "GET");
        assert_eq!(parsed.uri, "/api/v1");
        assert_eq!(parsed.headers.len(), 1);
    }

    #[test]
    fn response_status_is_parsed() {
        let head = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n";
        let parsed = parse_response_head(head).unwrap();
        assert_eq!(parsed.status, 204);
        assert_eq!(parsed.reason, "No Content");
    }

    #[test]
    fn chunked_bodies_are_detected() {
        let headers = vec![("Transfer-Encoding".to_owned(), "chunked".to_owned())];
        assert!(is_chunked(&headers));
        assert_eq!(content_length(&headers), None);
    }

    #[test]
    fn capture_ring_is_bounded_and_redacts() {
        let store = CaptureStore::default();
        for _ in 0..(MAX_CAPTURED_REQUESTS + 5) {
            store
                .begin(1, "GET", "https://a/x", "a", "规则", "DIRECT")
                .request_headers(&[("Authorization".to_owned(), "t".to_owned())])
                .finish();
        }
        assert_eq!(store.count(), MAX_CAPTURED_REQUESTS);
        assert_eq!(store.dropped(), 5);
        let views = store.snapshot();
        assert_eq!(views[0].request_headers[0].value, REDACTED);
    }

    #[tokio::test]
    async fn read_head_stops_at_the_blank_line_and_keeps_the_body() {
        let mut wire = Vec::new();
        wire.extend_from_slice(b"GET /a HTTP/1.1\r\nHost: x\r\n\r\nBODY");
        let mut reader = BufReader::new(&wire[..]);
        let head = read_head(&mut reader, MAX_HTTP_HEAD).await.unwrap();
        assert_eq!(head, b"GET /a HTTP/1.1\r\nHost: x\r\n\r\n");
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest, b"BODY");
    }

    #[tokio::test]
    async fn read_head_enforces_the_cap() {
        let mut wire = Vec::new();
        wire.extend_from_slice(b"GET / HTTP/1.1\r\n");
        for _ in 0..200 {
            wire.extend_from_slice(b"X-Long: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n");
        }
        wire.extend_from_slice(b"\r\n");
        let mut reader = BufReader::new(&wire[..]);
        assert!(read_head(&mut reader, 1024).await.is_err());
    }

    #[tokio::test]
    async fn body_writer_round_trip() {
        let mut sink = Vec::new();
        sink.write_all(b"payload").await.unwrap();
        assert_eq!(sink, b"payload");
    }
}
