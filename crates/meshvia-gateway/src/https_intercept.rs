//! HTTPS interception loop for a single CONNECT tunnel.
//!
//! This module owns the only place where MeshVia terminates client TLS. It is
//! entered **only** when the user enabled debugging *and* authorized the exact
//! host. Every other connection stays the untouched blind tunnel in
//! `inbound.rs`.
//!
//! Design constraints inherited from the roadmap:
//! - the route decision is passed in, so an intercepted request still uses the
//!   outbound policy selected; we never re-route and never fall back to DIRECT
//!   when a node fails;
//! - upstream TLS always verifies against platform trust anchors;
//! - a frame we cannot restructure (chunked, oversized) is relayed verbatim and
//!   reported, not silently rewritten.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use meshvia_types::{ErrorCode, MeshError};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

use crate::connections::{
    ConnectionFailure, ConnectionHandle, ConnectionStatus, FailureCategory, OutboundRef, RuleRef,
};
use crate::https_debug::{
    body_preview, build_request_head, build_response_head, content_length, is_chunked, limitations,
    parse_request_head, parse_response_head, read_head, redact_headers, set_header, wants_close,
    CaptureStore, DebugCa, HeaderPair, HttpRequestView, HttpsDebugSettings, HttpsDebugView,
    LeafCache, RequestHead, ScriptRunView, MAX_HTTP_HEAD,
};
use crate::inbound::InboundOutbound;
use crate::proxy::ProxyTarget;
use crate::script::{
    HttpMessage, MockResponse, ScriptEngine, ScriptJob, ScriptOutcome, ScriptStage, SCRIPT_MAX_BODY,
};
use crate::sgmodule::{ModuleRegistry, ModuleScript};

/// Live debugging state shared by the ingress and the desktop command layer.
pub struct HttpsDebugRuntime {
    settings: RwLock<HttpsDebugSettings>,
    ca: RwLock<Option<Arc<DebugCa>>>,
    leaves: LeafCache,
    capture: Arc<CaptureStore>,
    scripts: Arc<ScriptEngine>,
    modules: RwLock<ModuleRegistry>,
}

impl Default for HttpsDebugRuntime {
    fn default() -> Self {
        Self::new(HttpsDebugSettings::default())
    }
}

impl HttpsDebugRuntime {
    pub fn new(settings: HttpsDebugSettings) -> Self {
        Self {
            settings: RwLock::new(settings),
            ca: RwLock::new(None),
            leaves: LeafCache::default(),
            capture: Arc::new(CaptureStore::default()),
            scripts: Arc::new(ScriptEngine::new()),
            modules: RwLock::new(ModuleRegistry::default()),
        }
    }

    pub fn settings(&self) -> HttpsDebugSettings {
        self.settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_settings(&self, settings: HttpsDebugSettings) -> Result<(), MeshError> {
        settings.validate()?;
        let disabling = !settings.enabled;
        *self
            .settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = settings;
        if disabling {
            // Disabling drops captured bodies immediately, which is what
            // "默认不落盘" plus an explicit off switch must mean.
            self.capture.clear();
        }
        Ok(())
    }

    pub fn install_ca(&self, ca: Arc<DebugCa>) {
        self.leaves.clear();
        *self
            .ca
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ca);
    }

    pub fn remove_ca(&self) {
        self.leaves.clear();
        self.capture.clear();
        *self
            .ca
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn ca(&self) -> Option<Arc<DebugCa>> {
        self.ca
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn capture(&self) -> Arc<CaptureStore> {
        self.capture.clone()
    }

    pub fn requests(&self) -> Vec<HttpRequestView> {
        self.capture.snapshot()
    }

    pub fn clear_capture(&self) {
        self.capture.clear();
    }

    pub fn modules(&self) -> ModuleRegistry {
        self.modules
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Replace the active module set. The registry computes the next set first
    /// and only commits it when every enabled module is runnable, so a failed
    /// change keeps the previous behaviour.
    pub fn replace_modules(&self, registry: ModuleRegistry) -> Result<(), MeshError> {
        let mut next = registry;
        next.recompute()?;
        *self
            .modules
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
        Ok(())
    }

    pub fn should_intercept(&self, host: &str) -> bool {
        self.ca().is_some() && self.settings().authorizes(host)
    }

    pub fn view(&self) -> HttpsDebugView {
        let settings = self.settings();
        let ca = self.ca();
        let (runs, failures, timeouts) = self.scripts.stats();
        let mut limits = limitations();
        limits.push(format!(
            "脚本并发上限 {}；已运行 {runs} 次，失败 {failures} 次，超时 {timeouts} 次。",
            crate::script::SCRIPT_MAX_CONCURRENCY
        ));
        HttpsDebugView {
            settings,
            ca_present: ca.is_some(),
            ca_fingerprint: ca.as_ref().map(|ca| ca.fingerprint().to_owned()),
            ca_created_at_ms: ca.as_ref().map(|ca| ca.created_at_ms()),
            ca_cert_pem: ca.as_ref().map(|ca| ca.cert_pem().to_owned()),
            captured_requests: self.capture.count(),
            dropped_requests: self.capture.dropped(),
            limitations: limits,
        }
    }
}

/// Stable failure classes exposed to the UI. The frontend maps these identifiers
/// to labels; it never has to inspect diagnostic text to tell failures apart.
pub mod failure_kind {
    pub const CLIENT_REJECTED_CA: &str = "client_rejected_ca";
    pub const PROTOCOL_UNSUPPORTED: &str = "protocol_unsupported";
    pub const INVALID_HTTP: &str = "invalid_http";
    pub const UPSTREAM_CONNECT: &str = "upstream_connect_failed";
    pub const UPSTREAM_TLS: &str = "upstream_tls_verification";
    pub const UPSTREAM_IO: &str = "upstream_io";
    pub const INTERNAL: &str = "internal";
}

/// Why an interception attempt stopped, so the connection record and the HTTP
/// view tell the truth instead of showing a bare "closed".
struct InterceptStop {
    kind: &'static str,
    category: FailureCategory,
    code: ErrorCode,
    detail: String,
    /// HTTP status written back when the failure happened before a response
    /// started; `0` means the client connection is already unusable.
    status: u16,
    /// True once a response head was already written; a failure after that must
    /// not append a second HTTP response.
    response_started: bool,
    method: Option<String>,
    url: Option<String>,
}

impl InterceptStop {
    fn protocol_unsupported(detail: String) -> Self {
        Self {
            kind: failure_kind::PROTOCOL_UNSUPPORTED,
            category: FailureCategory::Unsupported,
            code: ErrorCode::PlatformUnsupported,
            detail,
            status: 400,
            response_started: false,
            method: None,
            url: None,
        }
    }

    fn upstream_connect(detail: String) -> Self {
        Self {
            kind: failure_kind::UPSTREAM_CONNECT,
            category: FailureCategory::TargetUnreachable,
            code: ErrorCode::PlatformIo,
            detail,
            status: 502,
            response_started: false,
            method: None,
            url: None,
        }
    }

    fn upstream_tls(detail: String) -> Self {
        Self {
            kind: failure_kind::UPSTREAM_TLS,
            category: FailureCategory::HandshakeFailed,
            code: ErrorCode::TlsVerificationFailed,
            detail,
            status: 502,
            response_started: false,
            method: None,
            url: None,
        }
    }

    fn upstream_io(detail: String) -> Self {
        Self {
            kind: failure_kind::UPSTREAM_IO,
            category: FailureCategory::TargetUnreachable,
            code: ErrorCode::PlatformIo,
            detail,
            status: 502,
            response_started: false,
            method: None,
            url: None,
        }
    }

    fn with_request(mut self, method: &str, url: &str) -> Self {
        self.method = Some(method.to_owned());
        self.url = Some(url.to_owned());
        self
    }

    fn after_response(mut self) -> Self {
        self.response_started = true;
        self
    }
}

/// Route context captured at CONNECT time. Passing it in keeps the record
/// truthful even if the user changes rules while the tunnel is open.
#[derive(Clone)]
pub struct InterceptRoute {
    pub rule: RuleRef,
    pub outbound: OutboundRef,
}

/// Terminate TLS for one authorized CONNECT tunnel and proxy HTTP/1.1 inside it.
pub async fn intercept_tunnel(
    client: TcpStream,
    target: ProxyTarget,
    route: InterceptRoute,
    connector: Arc<dyn InboundOutbound>,
    handle: ConnectionHandle,
    debug: Arc<HttpsDebugRuntime>,
) -> Result<(), MeshError> {
    let Some(ca) = debug.ca() else {
        return Err(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "HTTPS 调试未安装 CA",
        ));
    };
    let server_config = match debug.leaves.get(&ca, &target.host) {
        Ok(config) => config,
        Err(error) => {
            record_failure(
                &handle,
                &debug,
                &target,
                &route,
                FailureCategory::Internal,
                error.code,
                failure_kind::INTERNAL,
                error
                    .context
                    .clone()
                    .unwrap_or_else(|| "无法生成调试证书".to_owned()),
                "-",
                &format!("https://{}/", target.host),
            );
            return Ok(());
        }
    };
    let acceptor = TlsAcceptor::from(server_config);
    let client_tls = match acceptor.accept(client).await {
        Ok(stream) => stream,
        Err(error) => {
            // Three different things can go wrong at this point and the UI must
            // not blur them: the client rejected our debugging CA, the client
            // and proxy share no ALPN protocol, or another TLS failure.
            let text = error.to_string();
            let lowered = text.to_ascii_lowercase();
            let protocol_mismatch = lowered.contains("application protocol")
                || lowered.contains("alpn")
                || lowered.contains("no_application_protocol");
            if protocol_mismatch {
                record_failure(
                    &handle,
                    &debug,
                    &target,
                    &route,
                    FailureCategory::Unsupported,
                    ErrorCode::PlatformUnsupported,
                    failure_kind::PROTOCOL_UNSUPPORTED,
                    format!(
                        "协议不支持：客户端与调试代理没有共同的 ALPN 协议（首版仅支持 http/1.1）：{error}"
                    ),
                    "-",
                    &format!("https://{}/", target.host),
                );
            } else {
                // Most often the client does not trust the debug CA, or pins a
                // certificate. Report it readably instead of looking like a
                // plain disconnect.
                record_failure(
                    &handle,
                    &debug,
                    &target,
                    &route,
                    FailureCategory::HandshakeFailed,
                    ErrorCode::TlsVerificationFailed,
                    failure_kind::CLIENT_REJECTED_CA,
                    format!("客户端拒绝调试 CA（未信任或启用了证书固定）：{error}"),
                    "-",
                    &format!("https://{}/", target.host),
                );
            }
            return Ok(());
        }
    };

    let (client_read, mut client_write) = tokio::io::split(client_tls);
    let mut reader = BufReader::new(client_read);

    loop {
        let head = match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            read_head(&mut reader, MAX_HTTP_HEAD),
        )
        .await
        {
            Ok(Ok(head)) => head,
            Ok(Err(_)) => break,
            Err(_) => break,
        };
        let request = match parse_request_head(&head) {
            Ok(request) => request,
            Err(error) => {
                let detail = error
                    .context
                    .clone()
                    .unwrap_or_else(|| "HTTP 请求无法解析".to_owned());
                let first_line = String::from_utf8_lossy(&head)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                // A client that negotiated HTTP/1.1 but still sends an HTTP/2
                // preface (or an unsupported version) is a protocol limitation,
                // not a malformed request.
                let unsupported_version = first_line.contains("HTTP/2")
                    || first_line.contains("HTTP/3")
                    || first_line.contains("HTTP/0.");
                let status = if unsupported_version { 505 } else { 400 };
                let _ = client_write
                    .write_all(&build_response_head(
                        status,
                        reason_phrase(status),
                        &[("Connection".to_owned(), "close".to_owned())],
                    ))
                    .await;
                // Send `close_notify` so a strict TLS client sees a complete
                // response instead of a truncated connection.
                let _ = client_write.shutdown().await;
                let (category, code, kind) = if unsupported_version {
                    (
                        FailureCategory::Unsupported,
                        ErrorCode::PlatformUnsupported,
                        failure_kind::PROTOCOL_UNSUPPORTED,
                    )
                } else {
                    (
                        FailureCategory::IoError,
                        ErrorCode::InvalidFrame,
                        failure_kind::INVALID_HTTP,
                    )
                };
                let detail = if unsupported_version {
                    format!("协议不支持：{first_line}；首版只支持 HTTP/1.1。")
                } else {
                    detail
                };
                record_failure(
                    &handle,
                    &debug,
                    &target,
                    &route,
                    category,
                    code,
                    kind,
                    detail,
                    "-",
                    &format!("https://{}/", target.host),
                );
                return Ok(());
            }
        };

        let keep_alive = !wants_close(&request.headers, &request.version);
        match handle_one(
            &mut reader,
            &mut client_write,
            &target,
            &route,
            connector.clone(),
            &debug,
            &handle,
            request,
            keep_alive,
        )
        .await
        {
            Ok(true) => continue,
            Ok(false) => {
                // Send TLS `close_notify` before dropping the stream. A strict
                // client otherwise reports "peer closed without close_notify"
                // and the user would see a truncated response even though every
                // byte was written.
                let _ = client_write.shutdown().await;
                handle.finish_closed(Some("连接已结束".to_owned()));
                return Ok(());
            }
            Err(stop) => {
                if !stop.response_started && stop.status != 0 {
                    let body = format!("MeshVia: {}", stop.detail);
                    let head = build_response_head(
                        stop.status,
                        reason_phrase(stop.status),
                        &[
                            (
                                "Content-Type".to_owned(),
                                "text/plain; charset=utf-8".to_owned(),
                            ),
                            ("Content-Length".to_owned(), body.len().to_string()),
                            ("Connection".to_owned(), "close".to_owned()),
                        ],
                    );
                    let _ = client_write.write_all(&head).await;
                    let _ = client_write.write_all(body.as_bytes()).await;
                }
                let _ = client_write.shutdown().await;
                let default_url = format!("https://{}/", target.host);
                record_failure(
                    &handle,
                    &debug,
                    &target,
                    &route,
                    stop.category,
                    stop.code,
                    stop.kind,
                    stop.detail,
                    stop.method.as_deref().unwrap_or("-"),
                    stop.url.as_deref().unwrap_or(&default_url),
                );
                return Ok(());
            }
        }
    }
    handle.finish_closed(Some("连接已结束".to_owned()));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_failure(
    handle: &ConnectionHandle,
    debug: &HttpsDebugRuntime,
    target: &ProxyTarget,
    route: &InterceptRoute,
    category: FailureCategory,
    code: ErrorCode,
    kind: &str,
    detail: String,
    method: &str,
    url: &str,
) {
    debug
        .capture
        .begin(
            handle.id(),
            method,
            url,
            &target.host,
            &route.rule.label,
            &route.outbound.label,
        )
        .failure_kind(kind)
        .failure(detail.clone())
        .note(format!(
            "出口保持为「{}」，未回退直连。",
            route.outbound.label
        ))
        .finish();
    handle.finish_failed(
        ConnectionStatus::Failed,
        ConnectionFailure::new(category, Some(code.name().to_owned()), Some(detail)),
    );
}

/// Handles exactly one request/response exchange. Returns whether the client
/// connection can be reused for another request.
#[allow(clippy::too_many_arguments)]
async fn handle_one<W>(
    reader: &mut BufReader<impl AsyncRead + Unpin>,
    client_write: &mut W,
    target: &ProxyTarget,
    route: &InterceptRoute,
    connector: Arc<dyn InboundOutbound>,
    debug: &Arc<HttpsDebugRuntime>,
    handle: &ConnectionHandle,
    request: RequestHead,
    keep_alive: bool,
) -> Result<bool, InterceptStop>
where
    W: AsyncWrite + Unpin,
{
    let url = format!("https://{}{}", target.host, request.uri);
    let requested_len = content_length(&request.headers);
    let overflow = requested_len.is_some_and(|length| length > SCRIPT_MAX_BODY);
    let mut body = Vec::new();
    if let Some(length) = requested_len {
        // Even an oversized body is drained so the connection stays in sync;
        // it simply does not reach a script.
        body = read_body(reader, length).await?;
    }
    handle.add_upload(body.len() as u64);

    let mut capture = debug.capture.begin(
        handle.id(),
        &request.method,
        &url,
        &target.host,
        &route.rule.label,
        &route.outbound.label,
    );
    capture = capture.request_headers(&request.headers);
    let mut notes = Vec::new();
    if overflow {
        notes.push(format!(
            "请求正文超过 {SCRIPT_MAX_BODY} 字节脚本上限，按原样转发且不参与改写。"
        ));
    }
    if is_chunked(&request.headers) {
        notes.push("请求使用 chunked 编码，首版不解析该正文。".to_owned());
    }

    // ---- request scripts ------------------------------------------------
    let mut headers = request.headers.clone();
    let mut outgoing_body = body.clone();
    let mut scripts = Vec::new();
    let mut mock: Option<MockResponse> = None;
    if !overflow {
        for job in module_jobs(debug, &target.host, ScriptStage::Request) {
            let message = http_message(&request.method, &url, None, &headers, &outgoing_body);
            let outcome = debug.scripts.run(job, message).await;
            if outcome.failed() {
                notes.push(format!(
                    "脚本「{} / {}」({}) 结果：{}，请求按原样继续。",
                    outcome.module, outcome.script, outcome.stage, outcome.outcome
                ));
            }
            scripts.push(script_view(&outcome));
            if let Some(output) = &outcome.output {
                if let Some(new_headers) = &output.headers {
                    headers = pairs(new_headers);
                }
                if let Some(new_body) = &output.body {
                    outgoing_body = new_body.as_bytes().to_vec();
                }
                if let Some(response) = &output.response {
                    mock = Some(response.clone());
                }
            }
        }
    }

    // ---- local mock -----------------------------------------------------
    if let Some(mock) = mock {
        let status = mock.status.unwrap_or(200);
        let mut response_headers =
            mock.headers.as_ref().map(pairs).unwrap_or_else(|| {
                vec![("Content-Type".to_owned(), "application/json".to_owned())]
            });
        let body_bytes = mock.body.unwrap_or_default().into_bytes();
        set_header(
            &mut response_headers,
            "Content-Length",
            &body_bytes.len().to_string(),
        );
        set_header(&mut response_headers, "Connection", "close");
        client_write
            .write_all(&build_response_head(
                status,
                reason_phrase(status),
                &response_headers,
            ))
            .await
            .map_err(|error| {
                InterceptStop::upstream_io(format!("写回 Mock 失败：{error}"))
                    .with_request(&request.method, &url)
            })?;
        client_write.write_all(&body_bytes).await.map_err(|error| {
            InterceptStop::upstream_io(format!("写回 Mock 失败：{error}"))
                .with_request(&request.method, &url)
                .after_response()
        })?;
        handle.add_download(body_bytes.len() as u64);
        let (request_preview, truncated) = body_preview(&body, SCRIPT_MAX_BODY);
        let mut builder = capture
            .status(status)
            .request_headers(&headers)
            .response_headers(&response_headers)
            .request_body(request_preview, truncated, false)
            .response_body(body_preview(&body_bytes, SCRIPT_MAX_BODY).0);
        for script in scripts {
            builder = builder.script(script);
        }
        for note in notes {
            builder = builder.note(note);
        }
        builder
            .note("本地 Mock：本次请求未发往上游。".to_owned())
            .finish();
        return Ok(false);
    }

    // ---- upstream -------------------------------------------------------
    // One upstream connection per request with `Connection: close` keeps the
    // framing unambiguous. This is a deliberate first-version simplification
    // and is reported in the capture notes rather than hidden.
    set_header(&mut headers, "Connection", "close");
    let upstream = connector.connect(target).await.map_err(|error| {
        InterceptStop::upstream_connect(format!(
            "出口「{}」连接上游失败：{}",
            route.outbound.label,
            error
                .context
                .clone()
                .unwrap_or_else(|| error.code.name().to_owned())
        ))
        .with_request(&request.method, &url)
    })?;
    let server_name = ServerName::try_from(target.host.clone()).map_err(|_| {
        InterceptStop::upstream_connect("目标主机名无法用于 TLS".to_owned())
            .with_request(&request.method, &url)
    })?;
    let tls = tokio_rustls::TlsConnector::from(crate::https_debug::upstream_tls_config())
        .connect(server_name, upstream)
        .await
        .map_err(|error| {
            // The wording matters: an unverifiable upstream is reported, never
            // worked around by disabling verification.
            InterceptStop::upstream_tls(format!(
                "上游证书验证失败（证书固定、自签或不受信任）：{error}"
            ))
            .with_request(&request.method, &url)
        })?;
    let (mut up_read, mut up_write) = tokio::io::split(tls);

    let forward = build_request_head(&request.method, &request.uri, "HTTP/1.1", &headers);
    up_write.write_all(&forward).await.map_err(|error| {
        InterceptStop::upstream_io(format!("转发请求头失败：{error}"))
            .with_request(&request.method, &url)
    })?;
    if !outgoing_body.is_empty() {
        up_write.write_all(&outgoing_body).await.map_err(|error| {
            InterceptStop::upstream_io(format!("转发请求正文失败：{error}"))
                .with_request(&request.method, &url)
        })?;
    }
    handle.add_upload((forward.len() + outgoing_body.len()) as u64);

    let mut up_reader = BufReader::new(&mut up_read);
    let response_head = read_head(&mut up_reader, MAX_HTTP_HEAD)
        .await
        .map_err(|error| {
            InterceptStop::upstream_io(
                error
                    .context
                    .clone()
                    .unwrap_or_else(|| "读取上游响应失败".to_owned()),
            )
            .with_request(&request.method, &url)
        })?;
    let response = parse_response_head(&response_head).map_err(|error| {
        InterceptStop::upstream_io(
            error
                .context
                .clone()
                .unwrap_or_else(|| "上游响应无法解析".to_owned()),
        )
        .with_request(&request.method, &url)
    })?;

    let chunked = is_chunked(&response.headers);
    let mut response_body = Vec::new();
    if !chunked {
        match content_length(&response.headers) {
            Some(length) => {
                response_body = read_body(&mut up_reader, length).await?;
            }
            None => {
                // No framing header: the body runs to EOF because we sent
                // `Connection: close`.
                up_reader
                    .read_to_end(&mut response_body)
                    .await
                    .map_err(|error| {
                        InterceptStop::upstream_io(format!("读取上游正文失败：{error}"))
                            .with_request(&request.method, &url)
                    })?;
            }
        }
    }

    if chunked {
        // Rewriting chunked framing correctly needs a full chunk parser.
        // Relaying it unchanged and saying so beats emitting broken framing.
        notes.push("上游使用 chunked 编码，正文按原样透传，未参与改写。".to_owned());
    }

    // ---- response scripts ----------------------------------------------
    let mut response_headers = response.headers.clone();
    let mut status = response.status;
    let mut body_changed = false;
    if !chunked && response_body.len() <= SCRIPT_MAX_BODY {
        for job in module_jobs(debug, &target.host, ScriptStage::Response) {
            let message = http_message(
                &request.method,
                &url,
                Some(status),
                &response_headers,
                &response_body,
            );
            let outcome = debug.scripts.run(job, message).await;
            if outcome.failed() {
                notes.push(format!(
                    "脚本「{} / {}」({}) 结果：{}，响应按原样返回。",
                    outcome.module, outcome.script, outcome.stage, outcome.outcome
                ));
            }
            scripts.push(script_view(&outcome));
            if let Some(output) = &outcome.output {
                if let Some(new_headers) = &output.headers {
                    response_headers = pairs(new_headers);
                }
                if let Some(new_body) = &output.body {
                    response_body = new_body.as_bytes().to_vec();
                    body_changed = true;
                }
                if let Some(new_status) = output.status {
                    status = new_status;
                }
            }
        }
    } else if !chunked {
        notes.push(format!(
            "上游正文超过 {SCRIPT_MAX_BODY} 字节脚本上限，未参与响应改写。"
        ));
    }

    // ---- write back -----------------------------------------------------
    if chunked {
        client_write
            .write_all(&build_response_head(
                status,
                reason_phrase(status),
                &response_headers,
            ))
            .await
            .map_err(|error| {
                InterceptStop::upstream_io(format!("写回响应头失败：{error}"))
                    .with_request(&request.method, &url)
            })?;
        let copied = tokio::io::copy(&mut up_reader, client_write)
            .await
            .map_err(|error| {
                InterceptStop::upstream_io(format!("透传 chunked 正文失败：{error}"))
                    .with_request(&request.method, &url)
                    .after_response()
            })?;
        handle.add_download(copied);
        let (request_preview, truncated) = body_preview(&body, SCRIPT_MAX_BODY);
        let mut builder = capture
            .status(status)
            .request_headers(&headers)
            .response_headers(&response_headers)
            .request_body(request_preview, truncated, false);
        for script in scripts {
            builder = builder.script(script);
        }
        for note in notes {
            builder = builder.note(note);
        }
        builder.finish();
        return Ok(false);
    }

    if body_changed {
        set_header(
            &mut response_headers,
            "Content-Length",
            &response_body.len().to_string(),
        );
    }
    set_header(
        &mut response_headers,
        "Connection",
        if keep_alive { "keep-alive" } else { "close" },
    );
    client_write
        .write_all(&build_response_head(
            status,
            reason_phrase(status),
            &response_headers,
        ))
        .await
        .map_err(|error| {
            InterceptStop::upstream_io(format!("写回响应头失败：{error}"))
                .with_request(&request.method, &url)
        })?;
    client_write
        .write_all(&response_body)
        .await
        .map_err(|error| {
            InterceptStop::upstream_io(format!("写回响应正文失败：{error}"))
                .with_request(&request.method, &url)
                .after_response()
        })?;
    handle.add_download(response_body.len() as u64);

    let (request_preview, truncated) = body_preview(&body, SCRIPT_MAX_BODY);
    let response_preview = body_preview(&response_body, SCRIPT_MAX_BODY).0;
    let mut builder = capture
        .status(status)
        .request_headers(&headers)
        .response_headers(&response_headers)
        .request_body(request_preview, truncated, false)
        .response_body(response_preview);
    for script in scripts {
        builder = builder.script(script);
    }
    for note in notes {
        builder = builder.note(note);
    }
    builder.finish();
    Ok(keep_alive)
}

/// Read exactly `length` bytes, refusing a length the first version cannot
/// handle rather than allocating an attacker-chosen buffer.
async fn read_body(
    reader: &mut BufReader<impl AsyncRead + Unpin>,
    length: usize,
) -> Result<Vec<u8>, InterceptStop> {
    const MAX_DRAIN: usize = 8 * 1024 * 1024;
    if length > MAX_DRAIN {
        return Err(InterceptStop::protocol_unsupported(format!(
            "正文长度 {length} 字节超过首版上限 {MAX_DRAIN} 字节"
        )));
    }
    let mut buffer = vec![0u8; length];
    if length > 0 {
        reader
            .read_exact(&mut buffer)
            .await
            .map_err(|error| InterceptStop::upstream_io(format!("读取正文失败：{error}")))?;
    }
    Ok(buffer)
}

fn module_jobs(debug: &HttpsDebugRuntime, host: &str, stage: ScriptStage) -> Vec<ScriptJob> {
    let registry = debug.modules();
    let mut jobs = Vec::new();
    for module in registry.modules_for_host(host) {
        for script in &module.manifest.scripts {
            if script.stage != stage {
                continue;
            }
            // External scripts are never fetched in the first version, so they
            // cannot reach the runtime even if a manifest slipped through.
            let Some(source) = script.source.clone() else {
                continue;
            };
            jobs.push(ScriptJob {
                module: module.name.clone(),
                script: script.name.clone(),
                stage,
                source,
                argument: script.argument.clone(),
            });
        }
    }
    jobs
}

pub fn module_script_count(scripts: &[ModuleScript]) -> usize {
    scripts.len()
}

fn http_message(
    method: &str,
    url: &str,
    status: Option<u16>,
    headers: &[(String, String)],
    body: &[u8],
) -> HttpMessage {
    let map = redact_headers(headers)
        .into_iter()
        .map(|pair| (pair.name, pair.value))
        .collect::<BTreeMap<_, _>>();
    HttpMessage {
        method: Some(method.to_owned()),
        url: Some(url.to_owned()),
        status,
        headers: map,
        body: if body.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(body).into_owned())
        },
    }
}

fn pairs(map: &BTreeMap<String, String>) -> Vec<(String, String)> {
    map.iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn script_view(outcome: &ScriptOutcome) -> ScriptRunView {
    ScriptRunView {
        module: outcome.module.clone(),
        script: outcome.script.clone(),
        stage: outcome.stage.clone(),
        outcome: outcome.outcome.clone(),
        duration_ms: outcome.duration_ms,
        changed: outcome.changed.clone(),
        notes: outcome.notes.clone(),
        unsupported: outcome.unsupported.clone(),
        error: outcome.error.clone(),
    }
}

pub fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        418 => "I'm a teapot",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

/// Helper for the UI: which header names are masked in a capture view.
pub fn masked_header_names() -> &'static [&'static str] {
    crate::https_debug::sensitive_header_names()
}

#[allow(dead_code)]
fn header_pairs(pairs: &[HeaderPair]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|pair| (pair.name.clone(), pair.value.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(hosts: &[&str]) -> HttpsDebugSettings {
        HttpsDebugSettings {
            enabled: true,
            authorized_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
            max_body_bytes: 1024,
        }
    }

    #[test]
    fn interception_requires_ca_and_authorized_host() {
        let runtime = HttpsDebugRuntime::new(settings(&["app.test.local"]));
        // Enabled + authorized but no CA: nothing can be decrypted yet.
        assert!(!runtime.should_intercept("app.test.local"));
        runtime.install_ca(Arc::new(DebugCa::generate().unwrap()));
        assert!(runtime.should_intercept("app.test.local"));
        assert!(!runtime.should_intercept("other.test.local"));
        assert!(!runtime.should_intercept("sub.app.test.local"));
    }

    #[test]
    fn disabling_clears_captured_exchanges() {
        let runtime = HttpsDebugRuntime::new(HttpsDebugSettings::default());
        runtime.install_ca(Arc::new(DebugCa::generate().unwrap()));
        runtime
            .capture()
            .begin(1, "GET", "https://a/x", "a", "规则", "DIRECT")
            .finish();
        assert_eq!(runtime.requests().len(), 1);
        runtime
            .set_settings(HttpsDebugSettings {
                enabled: false,
                authorized_hosts: vec!["app.test.local".to_owned()],
                max_body_bytes: 1024,
            })
            .unwrap();
        assert!(runtime.requests().is_empty());
    }

    #[test]
    fn removing_the_ca_stops_interception() {
        let runtime = HttpsDebugRuntime::new(settings(&["app.test.local"]));
        runtime.install_ca(Arc::new(DebugCa::generate().unwrap()));
        assert!(runtime.should_intercept("app.test.local"));
        runtime.remove_ca();
        assert!(!runtime.should_intercept("app.test.local"));
        assert!(runtime.requests().is_empty());
    }

    #[test]
    fn view_reports_public_facts_only() {
        let runtime = HttpsDebugRuntime::new(HttpsDebugSettings::default());
        let view = runtime.view();
        assert!(!view.ca_present);
        assert!(view.ca_fingerprint.is_none());
        let ca = Arc::new(DebugCa::generate().unwrap());
        runtime.install_ca(ca.clone());
        let view = runtime.view();
        assert!(view.ca_present);
        assert_eq!(view.ca_fingerprint.clone().unwrap(), ca.fingerprint());
        let serialized = serde_json::to_string(&view).unwrap();
        assert!(!serialized.contains("PRIVATE KEY"));
    }

    #[test]
    fn message_redacts_sensitive_headers_before_a_script_sees_them() {
        let message = http_message(
            "GET",
            "https://a/x",
            None,
            &[
                ("Authorization".to_owned(), "Bearer secret".to_owned()),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            b"",
        );
        assert_eq!(
            message.headers.get("Authorization").unwrap(),
            crate::https_debug::redacted_placeholder()
        );
        assert!(!serde_json::to_string(&message)
            .unwrap()
            .contains("Bearer secret"));
    }

    #[test]
    fn reason_phrases_are_stable() {
        assert_eq!(reason_phrase(200), "OK");
        assert_eq!(reason_phrase(404), "Not Found");
        assert_eq!(reason_phrase(418), "I'm a teapot");
    }
}
