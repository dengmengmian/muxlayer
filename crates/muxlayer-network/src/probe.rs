//! Shared HTTP measurement for explicit probes and automatic recovery.
use http_body_util::Empty;
use hyper::{body::Bytes, client::conn::http1, header::HOST, Request};
use hyper_util::rt::TokioIo;
use meshvia_gateway::{
    inbound::{InboundOutbound, ProxyStream},
    proxy::{ProxyHandshake, ProxyTarget},
};
use std::time::{Duration, Instant};
use url::Url;

pub const DEFAULT: &str = "https://www.gstatic.com/generate_204";
const BACKUP: &str = "https://cp.cloudflare.com/generate_204";

pub fn parse(raw: &str) -> Option<(Url, ProxyTarget)> {
    if raw.len() > crate::config::MAX_PROBE_URL_LEN
        || raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let url = if raw.contains("://") {
        Url::parse(raw).ok()?
    } else {
        // Old configurations used HOST:PORT.
        let (_, port) = raw.rsplit_once(':')?;
        let scheme = if port.parse::<u16>().ok()? == 443 {
            "https"
        } else {
            "http"
        };
        Url::parse(&format!("{scheme}://{raw}")).ok()?
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = url.host_str()?.trim_matches(['[', ']']);
    let target = ProxyTarget::new(host, url.port_or_known_default()?).ok()?;
    Some((url, target))
}

#[derive(Debug, Clone, Copy)]
pub enum Failure {
    Auth,
    Timeout,
    Connect,
    Target,
    Dns,
    Permission,
}

impl Failure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Auth => "authentication",
            Self::Timeout => "timeout",
            Self::Connect => "connection",
            Self::Target => "target",
            Self::Dns => "dns",
            Self::Permission => "permission",
        }
    }
    pub fn handshake(self) -> ProxyHandshake {
        match self {
            Self::Auth => ProxyHandshake::AuthenticationFailed,
            Self::Timeout => ProxyHandshake::Timeout,
            Self::Target => ProxyHandshake::Rejected,
            _ => ProxyHandshake::Unreachable,
        }
    }
}

pub struct Measurement {
    pub target: String,
    pub result: Result<u64, Failure>,
}

pub async fn measure(connector: &dyn InboundOutbound, raw: &str) -> Measurement {
    let Some((url, target)) = parse(raw) else {
        return Measurement {
            target: String::new(),
            result: Err(Failure::Target),
        };
    };
    let backup = if target.host.trim_end_matches('.') == "cp.cloudflare.com" {
        DEFAULT
    } else {
        BACKUP
    };
    let mut first = None;
    for (url, target) in [
        (url, target),
        parse(backup).expect("valid built-in probe URL"),
    ] {
        let result =
            tokio::time::timeout(Duration::from_secs(9), attempt(connector, &url, &target))
                .await
                .unwrap_or(Err(Failure::Timeout));
        let measurement = Measurement {
            target: url.to_string(),
            result,
        };
        if result.is_ok() || matches!(result, Err(Failure::Auth | Failure::Permission)) {
            return measurement;
        }
        first.get_or_insert(measurement);
    }
    first.expect("primary probe always attempted")
}

async fn attempt(
    connector: &dyn InboundOutbound,
    url: &Url,
    target: &ProxyTarget,
) -> Result<u64, Failure> {
    let started = Instant::now();
    let mut stream = connector.connect(target).await.map_err(|e| {
        let text = e.context.as_deref().unwrap_or_default();
        if text.contains("rejected the supplied credentials")
            || text.contains("requires authentication")
        {
            return Failure::Auth;
        }
        match e.code.name() {
            "dns_resolution_failed" => Failure::Dns,
            "permission_denied" => Failure::Permission,
            "timeout" | "connection_timeout" | "platform_timeout" => Failure::Timeout,
            _ => Failure::Connect,
        }
    })?;
    if url.scheme() == "https" {
        let name = rustls_pki_types::ServerName::try_from(target.host.clone())
            .map_err(|_| Failure::Target)?;
        stream = Box::pin(
            tokio_rustls::TlsConnector::from(crate::dns::dot_tls_config())
                .connect(name, stream)
                .await
                .map_err(|_| Failure::Target)?,
        );
    }
    measure_http(stream, url, started).await
}

async fn measure_http(stream: ProxyStream, url: &Url, started: Instant) -> Result<u64, Failure> {
    use url::Position::*;
    let (mut sender, connection) = http1::handshake::<_, Empty<Bytes>>(TokioIo::new(stream))
        .await
        .map_err(|_| Failure::Target)?;
    let request = || {
        Request::head(&url[BeforePath..AfterQuery])
            .header(HOST, &url[BeforeHost..AfterPort])
            .body(Empty::<Bytes>::new())
            .map_err(|_| Failure::Target)
    };
    // Drive the connection in this future so cancellation also closes the socket.
    let requests = async move {
        let mut start = started;
        for round in 0..2 {
            let response = sender
                .send_request(request()?)
                .await
                .map_err(|_| Failure::Target)?;
            let ms = start.elapsed().as_millis() as u64;
            if !response.status().is_success() {
                return Err(Failure::Target);
            }
            drop(response);
            if round == 1 || sender.ready().await.is_err() {
                return Ok(ms);
            }
            start = Instant::now();
        }
        unreachable!()
    };
    let (result, _) = tokio::join!(requests, connection);
    result
}
