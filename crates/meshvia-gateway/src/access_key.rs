//! Outline / Shadowsocks access-key parsing.
//!
//! P0 validates the link format and extracts an endpoint and cipher. It does
//! not implement Shadowsocks crypto; the native adapter reports `unsupported`
//! until the core-selection ADR is accepted. Secrets stay in memory only and
//! are redacted from Debug output.

use std::net::IpAddr;

use base64::Engine;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::outbound::{
    OutboundAuthorization, OutboundCapabilities, OutboundKind, OutboundRegistration, ProviderId,
};
use crate::snapshot::ProxyEndpoint;
use meshvia_types::{ErrorCode, MeshError};

const MAX_LINK: usize = 4096;
const MAX_NAME: usize = 128;

/// One parsed Outline/Shadowsocks key. The password is intentionally not
/// serializable and is zeroized on drop.
pub struct OutlineAccessKey {
    pub method: String,
    pub host: String,
    pub port: u16,
    pub name: Option<String>,
    password: Zeroizing<String>,
}

impl std::fmt::Debug for OutlineAccessKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutlineAccessKey")
            .field("method", &self.method)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl OutlineAccessKey {
    pub fn endpoint(&self) -> ProxyEndpoint {
        ProxyEndpoint {
            host: self.host.clone(),
            port: self.port,
        }
    }

    pub fn password(&self) -> &str {
        &self.password
    }

    /// Build a registry record. The secret is not placed in the registry;
    /// the caller stores it in the platform secure store and records only a
    /// reference.
    pub fn registration(
        &self,
        secret_reference: impl Into<String>,
    ) -> Result<OutboundRegistration, MeshError> {
        Ok(OutboundRegistration {
            provider_id: ProviderId::parse("outline")?,
            device_id: None,
            kind: OutboundKind::Shadowsocks,
            endpoint: Some(self.endpoint()),
            capabilities: OutboundCapabilities {
                tcp: true,
                udp: true,
                ipv4: true,
                ipv6: true,
                dns: true,
                full_tunnel: true,
                subnet_forwarding: false,
                remote_sharing: false,
            },
            authorization: OutboundAuthorization::requires_grant(),
            configuration_reference: Some(format!(
                "outline:{}:{}:{}",
                self.method, self.host, self.port
            )),
            secret_reference: Some(secret_reference.into()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccessKeySummary {
    pub method: String,
    pub host: String,
    pub port: u16,
    pub name: Option<String>,
    pub supports_tcp: bool,
    pub supports_udp: bool,
    pub native_adapter: &'static str,
}

impl OutlineAccessKey {
    pub fn summary(&self) -> AccessKeySummary {
        AccessKeySummary {
            method: self.method.clone(),
            host: self.host.clone(),
            port: self.port,
            name: self.name.clone(),
            supports_tcp: true,
            supports_udp: true,
            native_adapter: "shadowsocks-rust-1.25.0",
        }
    }
}

pub fn parse(link: &str) -> Result<OutlineAccessKey, MeshError> {
    let link = link.trim();
    if link.is_empty() || link.len() > MAX_LINK {
        return Err(invalid("access key is empty or too long"));
    }
    let body = link
        .strip_prefix("ss://")
        .ok_or_else(|| invalid("Outline access key must start with ss://"))?;
    let (body, fragment) = body.split_once('#').unwrap_or((body, ""));
    let body = body.split('?').next().unwrap_or(body);
    let name = percent_decode(fragment).filter(|name| !name.is_empty());
    if name
        .as_ref()
        .is_some_and(|name| name.chars().count() > MAX_NAME || name.chars().any(char::is_control))
    {
        return Err(invalid("access key name is invalid"));
    }

    let (credentials, host, port) = if let Some((userinfo, authority)) = body.rsplit_once('@') {
        let decoded = decode_userinfo(userinfo)?;
        let (host, port) = split_authority(authority)?;
        (decoded, host, port)
    } else {
        let decoded = decode_base64(body)?;
        let (userinfo, authority) = decoded
            .rsplit_once('@')
            .ok_or_else(|| invalid("access key does not contain a server"))?;
        let (host, port) = split_authority(authority)?;
        (userinfo.to_owned(), host, port)
    };
    let (method, password) = credentials
        .split_once(':')
        .ok_or_else(|| invalid("access key does not contain method:password"))?;
    let method = method.trim().to_ascii_lowercase();
    if method.is_empty()
        || method.len() > 64
        || method.chars().any(char::is_control)
        || password.is_empty()
        || password.len() > 1024
    {
        return Err(invalid("access key cipher or password is invalid"));
    }
    validate_method(&method)?;
    Ok(OutlineAccessKey {
        method,
        host,
        port,
        name,
        password: Zeroizing::new(password.to_owned()),
    })
}

/// SIP002 permits both base64url userinfo (`method:password` encoded) and a
/// percent-encoded plain userinfo. Base64 alphabets never contain `:`, so the
/// presence of `:` distinguishes the plain form without guessing.
fn decode_userinfo(value: &str) -> Result<String, MeshError> {
    if value.contains(':') {
        percent_decode(value)
            .ok_or_else(|| invalid("access key userinfo is not valid percent-encoding"))
    } else {
        decode_base64(value)
    }
}

fn decode_base64(value: &str) -> Result<String, MeshError> {
    let value = value.trim_end_matches('=');
    let encoded = value.replace('-', "+").replace('_', "/");
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(encoded.as_bytes())
        .map_err(|_| invalid("access key is not valid base64"))?;
    if bytes.len() > MAX_LINK {
        return Err(invalid("decoded access key is too long"));
    }
    String::from_utf8(bytes).map_err(|_| invalid("decoded access key is not UTF-8"))
}

fn split_authority(authority: &str) -> Result<(String, u16), MeshError> {
    let authority = authority.trim().trim_end_matches('/');
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| invalid("access key IPv6 host is invalid"))?;
        let port = tail
            .strip_prefix(':')
            .and_then(|port| port.parse::<u16>().ok())
            .ok_or_else(|| invalid("access key port is invalid"))?;
        (host.to_owned(), port)
    } else {
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| invalid("access key port is missing"))?;
        let port = port
            .parse::<u16>()
            .map_err(|_| invalid("access key port is invalid"))?;
        (host.to_owned(), port)
    };
    if host.is_empty() || host.len() > 253 || host.chars().any(char::is_control) || port == 0 {
        return Err(invalid("access key server is invalid"));
    }
    if host.parse::<IpAddr>().is_err()
        && !host
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '.'))
    {
        return Err(invalid("access key host is invalid"));
    }
    Ok((host, port))
}

fn validate_method(method: &str) -> Result<(), MeshError> {
    const SUPPORTED: &[&str] = &[
        "aes-128-gcm",
        "aes-256-gcm",
        "chacha20-ietf-poly1305",
        "xchacha20-ietf-poly1305",
        "2022-blake3-aes-128-gcm",
        "2022-blake3-aes-256-gcm",
        "2022-blake3-chacha20-poly1305",
    ];
    if SUPPORTED.contains(&method) {
        Ok(())
    } else {
        Err(invalid("access key uses an unsupported cipher"))
    }
}

fn percent_decode(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut characters = value.bytes();
    while let Some(byte) = characters.next() {
        if byte == b'%' {
            let high = characters.next()?;
            let low = characters.next()?;
            let hex = [high, low];
            let text = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(text, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

fn invalid(message: &'static str) -> MeshError {
    MeshError::with_context(ErrorCode::InvalidConfiguration, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(credentials: &str, host: &str, name: &str) -> String {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("{credentials}@{host}"));
        format!("ss://{encoded}#{}", percent_encode(name))
    }

    fn percent_encode(value: &str) -> String {
        value
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                    (byte as char).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect()
    }

    #[test]
    fn parses_sip002_and_redacts_the_password() {
        let key = parse(&link(
            "aes-256-gcm:test-password",
            "outline.example:8388",
            "Home Node",
        ))
        .unwrap();
        assert_eq!(key.method, "aes-256-gcm");
        assert_eq!(key.host, "outline.example");
        assert_eq!(key.port, 8388);
        assert_eq!(key.name.as_deref(), Some("Home Node"));
        assert!(!format!("{key:?}").contains("test-password"));
        assert_eq!(key.summary().native_adapter, "shadowsocks-rust-1.25.0");
    }

    #[test]
    fn parses_sip002_plain_percent_encoded_userinfo() {
        let key = parse("ss://aes-128-gcm:test%2Dpassword@outline.example:8388#Plain").unwrap();
        assert_eq!(key.method, "aes-128-gcm");
        assert_eq!(key.password(), "test-password");
        assert_eq!(key.host, "outline.example");
        assert_eq!(key.port, 8388);
    }

    #[test]
    fn parses_ipv6_authority() {
        let key = parse(&link(
            "chacha20-ietf-poly1305:test-password",
            "[2001:db8::1]:443",
            "v6",
        ))
        .unwrap();
        assert_eq!(key.host, "2001:db8::1");
        assert_eq!(key.port, 443);
    }

    #[test]
    fn rejects_plaintext_or_unsupported_links() {
        assert!(parse("http://outline.example:8388").is_err());
        assert!(parse("ss://not-base64").is_err());
        let unsupported = base64::engine::general_purpose::STANDARD
            .encode("rot13:test-password@outline.example:8388");
        assert!(parse(&format!("ss://{unsupported}")).is_err());
        let missing_password =
            base64::engine::general_purpose::STANDARD.encode("aes-128-gcm@outline.example:8388");
        assert!(parse(&format!("ss://{missing_password}")).is_err());
    }

    #[test]
    fn registration_keeps_only_a_secret_reference() {
        let key = parse(&link(
            "aes-128-gcm:test-password",
            "outline.example:8388",
            "node",
        ))
        .unwrap();
        let registration = key.registration("secret://outline/test").unwrap();
        assert_eq!(registration.kind, OutboundKind::Shadowsocks);
        assert_eq!(
            registration.secret_reference.as_deref(),
            Some("secret://outline/test")
        );
        assert!(!format!("{registration:?}").contains("test-password"));
    }
}
