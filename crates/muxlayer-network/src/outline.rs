//! Outline Access Key / Shadowsocks configuration compatibility.
//!
//! This module converts Outline's static access keys (`ss://`), dynamic keys
//! (`ssconf://` / HTTPS-hosted configs), legacy Shadowsocks JSON and explicit
//! TunnelConfig YAML/JSON into the single node model used by the Network
//! Center. Unsupported transports, prefixes or nested strategy types are
//! rejected explicitly instead of being silently ignored.

use std::time::Duration;

use base64::Engine as _;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::config::{ConfigIssue, IssueSeverity};
use crate::error::{NetworkError, NetworkResult};

pub const MAX_OUTLINE_KEY_LEN: usize = 4096;
pub const MAX_OUTLINE_CONFIG_BYTES: usize = 64 * 1024;
pub const MAX_DYNAMIC_URL_LEN: usize = 2048;
pub const MAX_OUTLINE_NAME_LEN: usize = 64;
pub const OUTLINE_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
pub const OUTLINE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const OUTLINE_MAX_REDIRECTS: usize = 3;

/// Ciphers the native Shadowsocks adapter can actually run with the current
/// feature set. A cipher that only parses is not claimed as supported.
pub const SUPPORTED_CIPHERS: &[&str] = &[
    "aes-128-gcm",
    "aes-256-gcm",
    "chacha20-ietf-poly1305",
    "xchacha20-ietf-poly1305",
    "2022-blake3-aes-128-gcm",
    "2022-blake3-aes-256-gcm",
    "2022-blake3-chacha20-poly1305",
];

const MAX_CONFIG_DEPTH: usize = 16;
const MAX_CONFIG_NODES: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineAccessKeyParts {
    pub host: String,
    pub port: u16,
    pub method: String,
    pub password: Zeroizing<String>,
    pub name: Option<String>,
    pub outline_flag: bool,
}

impl OutlineAccessKeyParts {
    pub fn sanitized_summary(&self) -> String {
        format!("shadowsocks {} {}:{}", self.method, self.host, self.port)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OutlineNodeConfig {
    pub host: String,
    pub port: u16,
    pub method: String,
    pub password: Zeroizing<String>,
    /// True when the config declared a UDP transport matching TCP.
    pub udp_declared: bool,
}

impl std::fmt::Debug for OutlineNodeConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutlineNodeConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("method", &self.method)
            .field("password", &"<redacted>")
            .field("udp_declared", &self.udp_declared)
            .finish()
    }
}

impl OutlineNodeConfig {
    pub fn signature(&self) -> String {
        format!("{}:{}:{}", self.method, self.host, self.port)
    }
}

#[derive(Clone)]
pub struct OutlineDynamicSource {
    /// HTTPS URL to fetch. It is a credential: never log or serialize it.
    pub fetch_url: String,
    /// Entry name from the access-key fragment, already sanitized.
    pub name: Option<String>,
    /// Sanitized display label without path, query or token.
    pub source_label: String,
}

impl std::fmt::Debug for OutlineDynamicSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutlineDynamicSource")
            .field("name", &self.name)
            .field("source_label", &self.source_label)
            .field("fetch_url", &"<redacted-origin-only>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedOutlineConfig {
    pub payload: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineConfigShape {
    LegacyJson,
    ExplicitTransport,
    ServiceError,
    StaticLink,
}

#[derive(Clone)]
pub struct OutlineBundle {
    pub config: OutlineNodeConfig,
    pub label: Option<String>,
    pub issues: Vec<ConfigIssue>,
    pub source: String,
    pub udp_declared: bool,
    pub detected_format: String,
    pub feature_flags: Vec<String>,
}

impl std::fmt::Debug for OutlineBundle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutlineBundle")
            .field("host", &self.config.host)
            .field("port", &self.config.port)
            .field("method", &self.config.method)
            .field("password", &"<redacted>")
            .field("source", &self.source)
            .finish()
    }
}

fn outline_error(code: &str, message: impl Into<String>) -> NetworkError {
    NetworkError::new(code, message)
}

fn invalid(message: impl Into<String>) -> NetworkError {
    NetworkError::new("outline_invalid_config", message)
}

fn strip_bom(text: &str) -> &str {
    text.trim_start_matches('\u{feff}').trim()
}

pub fn parse_ss_access_key(link: &str) -> NetworkResult<OutlineAccessKeyParts> {
    let link = link.trim();
    if link.is_empty() || link.len() > MAX_OUTLINE_KEY_LEN {
        return Err(invalid("Outline Access Key 为空或过长"));
    }
    if link
        .chars()
        .any(|character| character.is_control() && character != '\t')
    {
        return Err(invalid("Outline Access Key 包含控制字符"));
    }
    let lower = link.to_ascii_lowercase();
    if !lower.starts_with("ss://") {
        return Err(invalid("Outline Access Key 必须以 ss:// 开头"));
    }
    let rest = &link[5..];
    let (body, fragment) = match rest.split_once('#') {
        Some((body, fragment)) => (body, Some(fragment)),
        None => (rest, None),
    };
    let name = match fragment {
        Some(raw) if !raw.is_empty() => {
            let decoded = percent_decode_strict(raw)?;
            if decoded.chars().any(char::is_control) {
                return Err(invalid("Outline Access Key 名称包含控制字符"));
            }
            sanitize_name(&decoded)
        }
        _ => None,
    };
    let (authority, query) = match body.split_once('?') {
        Some((authority, query)) => (authority, query),
        None => (body, ""),
    };
    let mut outline_flag = false;
    if !query.is_empty() {
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = percent_decode_strict(key)?;
            let value = percent_decode_strict(value)?;
            if key.is_empty() || key.len() > 64 {
                return Err(invalid("Outline Access Key 查询参数无效"));
            }
            if key.eq_ignore_ascii_case("outline") {
                if value.len() > 64 || value.chars().any(char::is_control) {
                    return Err(invalid("Outline Access Key outline 参数无效"));
                }
                outline_flag = true;
            } else {
                let shown: String = key
                    .chars()
                    .filter(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                    })
                    .take(32)
                    .collect();
                let shown = if shown.is_empty() {
                    "unknown".to_owned()
                } else {
                    shown
                };
                return Err(outline_error(
                    "outline_unsupported_transport",
                    format!("Outline Access Key 使用不支持的参数或插件：{shown}（当前原生 Shadowsocks 仅支持标准 TCP/UDP 传输）"),
                ));
            }
        }
    }
    let authority = authority.trim_end_matches('/');
    if authority.is_empty() {
        return Err(invalid("Outline Access Key 缺少服务器地址"));
    }
    let (credentials, hostport) = if let Some((userinfo, hostport)) = authority.rsplit_once('@') {
        let decoded_userinfo = decode_userinfo(userinfo)?;
        (decoded_userinfo, hostport.to_owned())
    } else {
        let decoded = decode_base64_flexible(authority)
            .ok_or_else(|| invalid("Outline Access Key 不是有效的 Base64"))?;
        let (credentials, hostport) = decoded
            .rsplit_once('@')
            .ok_or_else(|| invalid("Outline Access Key 缺少服务器地址"))?;
        (credentials.to_owned(), hostport.to_owned())
    };
    let (method, password) = credentials
        .split_once(':')
        .ok_or_else(|| invalid("Outline Access Key 缺少 method:password"))?;
    let method = method.trim().to_ascii_lowercase();
    validate_method(&method)?;
    validate_password(password)?;
    let hostport = percent_decode_strict(&hostport)?;
    let (host, port) = parse_host_port(&hostport)?;
    Ok(OutlineAccessKeyParts {
        host,
        port,
        method,
        password: Zeroizing::new(password.to_owned()),
        name,
        outline_flag,
    })
}

fn decode_userinfo(userinfo: &str) -> NetworkResult<String> {
    if userinfo.is_empty() {
        return Err(invalid("Outline Access Key 缺少 method:password"));
    }
    if userinfo.contains(':') {
        let decoded = percent_decode_strict(userinfo)?;
        if !decoded.contains(':') {
            return Err(invalid("Outline Access Key 缺少 method:password"));
        }
        return Ok(decoded);
    }
    if userinfo.contains('%') {
        let decoded = percent_decode_strict(userinfo)?;
        if decoded.contains(':') {
            return Ok(decoded);
        }
    }
    decode_base64_flexible(userinfo).ok_or_else(|| invalid("Outline Access Key 的 userinfo 无效"))
}

fn decode_base64_flexible(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_OUTLINE_KEY_LEN * 2 {
        return None;
    }
    if text
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return None;
    }
    let trimmed = text.trim_end_matches('=');
    let engines = [
        &base64::engine::general_purpose::STANDARD_NO_PAD,
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ];
    for engine in engines {
        if let Ok(bytes) = engine.decode(trimmed.as_bytes()) {
            if bytes.len() > MAX_OUTLINE_KEY_LEN {
                continue;
            }
            if let Ok(decoded) = String::from_utf8(bytes) {
                return Some(decoded);
            }
        }
    }
    None
}

fn percent_decode_strict(value: &str) -> NetworkResult<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(invalid("Outline Access Key 的百分号编码无效"));
            }
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            let (Some(high), Some(low)) = (high, low) else {
                return Err(invalid("Outline Access Key 的百分号编码无效"));
            };
            out.push((high * 16 + low) as u8);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).map_err(|_| invalid("Outline Access Key 不是 UTF-8 文本"))
}

fn parse_host_port(value: &str) -> NetworkResult<(String, u16)> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 260 {
        return Err(invalid("Outline 服务器地址或端口无效"));
    }
    let (host, port_text) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| invalid("Outline IPv6 地址格式无效"))?;
        let port_text = tail
            .strip_prefix(':')
            .ok_or_else(|| invalid("Outline 服务器缺少端口"))?;
        (host.to_owned(), port_text)
    } else {
        let (host, port_text) = trimmed
            .rsplit_once(':')
            .ok_or_else(|| invalid("Outline 服务器缺少端口"))?;
        (host.to_owned(), port_text)
    };
    if port_text.is_empty()
        || port_text.len() > 5
        || !port_text
            .chars()
            .all(|character| character.is_ascii_digit())
    {
        return Err(invalid("Outline 服务器端口无效"));
    }
    let port = port_text
        .parse::<u16>()
        .map_err(|_| invalid("Outline 服务器端口无效"))?;
    validate_host(&host)?;
    if port == 0 {
        return Err(invalid("Outline 服务器端口需为 1..=65535"));
    }
    Ok((host, port))
}

fn validate_host(host: &str) -> NetworkResult<()> {
    if host.is_empty()
        || host.len() > 253
        || host.chars().any(char::is_whitespace)
        || host.chars().any(char::is_control)
        || host.contains('/')
        || host.contains('@')
    {
        return Err(invalid("Outline 服务器主机名无效"));
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(());
    }
    if host
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_'))
    {
        return Ok(());
    }
    Err(invalid("Outline 服务器主机名无效"))
}

fn validate_method(method: &str) -> NetworkResult<()> {
    if method.is_empty()
        || method.len() > 64
        || method
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(invalid("Outline 加密方式无效"));
    }
    if SUPPORTED_CIPHERS.contains(&method) {
        return Ok(());
    }
    Err(outline_error(
        "outline_unsupported_cipher",
        format!(
            "Outline/Shadowsocks 加密方式 {method} 在当前原生运行时不受支持（可用：{}）",
            SUPPORTED_CIPHERS.join(" / ")
        ),
    ))
}

fn validate_password(password: &str) -> NetworkResult<()> {
    if password.is_empty() {
        return Err(invalid("Outline 密码不能为空"));
    }
    if password.len() > 1024 {
        return Err(invalid("Outline 密码过长"));
    }
    if password.contains('\0') {
        return Err(invalid("Outline 密码包含非法字符"));
    }
    Ok(())
}

fn check_depth_and_size(value: &Value) -> NetworkResult<()> {
    let mut stack: Vec<(&Value, usize)> = vec![(value, 1)];
    let mut nodes = 0usize;
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_CONFIG_DEPTH {
            return Err(invalid("Outline 配置嵌套层级过深"));
        }
        nodes += 1;
        if nodes > MAX_CONFIG_NODES {
            return Err(invalid("Outline 配置节点数量过多"));
        }
        match node {
            Value::Object(map) => {
                for child in map.values() {
                    stack.push((child, depth + 1));
                }
            }
            Value::Array(items) => {
                for child in items {
                    stack.push((child, depth + 1));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_json_or_yaml(payload: &str) -> NetworkResult<Value> {
    let trimmed = payload.trim();
    let value: Value = if trimmed.starts_with('{') || trimmed.starts_with('[') {
        serde_json::from_str(trimmed)
            .map_err(|_| invalid("Outline JSON 配置解析失败（格式无效或嵌套过深）"))?
    } else {
        serde_saphyr::from_str(trimmed)
            .map_err(|_| invalid("Outline YAML 配置解析失败（格式无效）"))?
    };
    check_depth_and_size(&value)?;
    Ok(value)
}

pub fn parse_config(payload: &str) -> NetworkResult<OutlineNodeConfig> {
    let payload = strip_bom(payload);
    if payload.is_empty() {
        return Err(invalid("Outline 配置内容为空"));
    }
    if payload.len() > MAX_OUTLINE_CONFIG_BYTES {
        return Err(invalid("Outline 配置内容超过 64KiB 上限"));
    }
    if payload.contains('\0') {
        return Err(invalid("Outline 配置包含非法控制字符"));
    }
    if payload.to_ascii_lowercase().starts_with("ss://") {
        let lines = payload
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .count();
        if lines > 1 {
            return Err(invalid(
                "Outline 动态配置包含多个节点链接，当前仅支持单一服务器配置",
            ));
        }
        let parts = parse_ss_access_key(payload)?;
        return Ok(OutlineNodeConfig {
            host: parts.host,
            port: parts.port,
            method: parts.method,
            password: parts.password,
            udp_declared: true,
        });
    }
    let value = parse_json_or_yaml(payload)?;
    let Some(root) = value.as_object() else {
        return Err(invalid("Outline 配置根节点必须是对象"));
    };
    if root.contains_key("error") && root.contains_key("transport") {
        return Err(invalid("Outline 配置不能同时包含 transport 与 error"));
    }
    if let Some(error) = root.get("error") {
        return Err(service_error_from_value(error));
    }
    if let Some(transport) = root.get("transport") {
        return parse_explicit_transport(transport);
    }
    if root.contains_key("$type") && (root.contains_key("tcp") || root.contains_key("udp")) {
        return parse_tcpudp_object(&value, false);
    }
    parse_legacy_object(root)
}

fn service_error_from_value(error: &Value) -> NetworkError {
    let (message, details) = match error {
        Value::Object(map) => {
            let message = map
                .get("message")
                .and_then(Value::as_str)
                .map(sanitize_message)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "服务端返回错误".to_owned());
            let details = map
                .get("details")
                .and_then(Value::as_str)
                .map(sanitize_message)
                .filter(|value| !value.is_empty());
            (message, details)
        }
        Value::String(text) => (sanitize_message(text), None),
        _ => ("服务端返回错误".to_owned(), None),
    };
    match details {
        Some(details) => NetworkError::with_detail(
            "outline_service_error",
            format!("Outline 动态配置返回错误：{message}"),
            details,
        ),
        None => outline_error(
            "outline_service_error",
            format!("Outline 动态配置返回错误：{message}"),
        ),
    }
}

fn sanitize_message(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn parse_legacy_object(root: &serde_json::Map<String, Value>) -> NetworkResult<OutlineNodeConfig> {
    for key in ["dialer", "dial", "websocket", "plugin"] {
        if root.contains_key(key) {
            return Err(outline_error(
                "outline_unsupported_transport",
                format!("Outline 配置使用了不支持的字段：{key}"),
            ));
        }
    }
    let server = root
        .get("server")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("Outline 配置缺少 server"))?;
    let port = parse_port_value(root.get("server_port"))
        .ok_or_else(|| invalid("Outline 配置缺少有效的 server_port"))?;
    let method = root
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| invalid("Outline 配置缺少 method"))?;
    validate_method(&method)?;
    let password = root
        .get("password")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("Outline 配置缺少 password"))?;
    validate_password(password)?;
    check_prefix(root.get("prefix"), "Outline 配置")?;
    let (host, port) = if server.contains(':') && !server.starts_with('[') {
        let (host, port_text) = server
            .rsplit_once(':')
            .ok_or_else(|| invalid("Outline server 字段无效"))?;
        if port_text
            .chars()
            .all(|character| character.is_ascii_digit())
            && root.get("server_port").is_none()
        {
            (
                host.to_owned(),
                parse_port_value(Some(&Value::String(port_text.to_owned())))
                    .ok_or_else(|| invalid("Outline 配置缺少有效的 server_port"))?,
            )
        } else {
            (server.to_owned(), port)
        }
    } else {
        (server.to_owned(), port)
    };
    validate_host(&host)?;
    Ok(OutlineNodeConfig {
        host,
        port,
        method,
        password: Zeroizing::new(password.to_owned()),
        udp_declared: true,
    })
}

fn parse_port_value(value: Option<&Value>) -> Option<u16> {
    let value = value?;
    let port = match value {
        Value::Number(number) => number.as_u64()?,
        Value::String(text) => text.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    (1..=65_535).contains(&port).then_some(port as u16)
}

fn check_prefix(value: Option<&Value>, context: &str) -> NetworkResult<()> {
    match value {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(text)) if text.is_empty() => Ok(()),
        Some(_) => Err(outline_error(
            "outline_unsupported_prefix",
            format!(
                "{context}使用了 Prefix 扩展；当前原生 Shadowsocks 运行时不支持 Prefix，已阻断导入"
            ),
        )),
    }
}

fn parse_explicit_transport(transport: &Value) -> NetworkResult<OutlineNodeConfig> {
    let Some(map) = transport.as_object() else {
        return Err(invalid("Outline transport 必须是对象"));
    };
    if map.contains_key("$type") {
        return parse_tcpudp_object(transport, true);
    }
    Err(invalid("Outline transport 缺少 $type"))
}

fn parse_tcpudp_object(
    value: &Value,
    require_tcpudp_type: bool,
) -> NetworkResult<OutlineNodeConfig> {
    let Some(map) = value.as_object() else {
        return Err(invalid("Outline transport 必须是对象"));
    };
    if let Some(kind) = map.get("$type").and_then(Value::as_str) {
        if kind != "tcpudp" {
            let shown = sanitize_message(kind);
            return Err(outline_error(
                "outline_unsupported_transport",
                format!("Outline 配置使用了当前不支持的传输类型：{shown}（仅支持 tcpudp + shadowsocks）"),
            ));
        }
    } else if require_tcpudp_type {
        return Err(invalid("Outline transport 缺少 $type"));
    }
    let tcp = map.get("tcp").ok_or_else(|| {
        outline_error(
            "outline_unsupported_transport",
            "Outline 配置缺少 TCP 传输；当前仅支持 TCP+UDP Shadowsocks",
        )
    })?;
    let tcp_config = parse_shadowsocks_dialer(tcp)?;
    let udp_declared = match map.get("udp") {
        None | Some(Value::Null) => false,
        Some(udp) => {
            let udp_config = parse_shadowsocks_dialer(udp)?;
            if udp_config.host != tcp_config.host
                || udp_config.port != tcp_config.port
                || udp_config.method != tcp_config.method
                || udp_config.password.as_str() != tcp_config.password.as_str()
            {
                return Err(outline_error(
                    "outline_unsupported_split_udp",
                    "Outline 配置的 TCP 与 UDP 使用不同的端点、加密方式或凭据；当前节点模型不支持分别配置",
                ));
            }
            true
        }
    };
    Ok(OutlineNodeConfig {
        udp_declared,
        ..tcp_config
    })
}

fn parse_shadowsocks_dialer(value: &Value) -> NetworkResult<OutlineNodeConfig> {
    let Some(map) = value.as_object() else {
        return Err(invalid("Outline 传输配置必须是对象"));
    };
    if let Some(kind) = map.get("$type").and_then(Value::as_str) {
        if kind != "shadowsocks" {
            return Err(outline_error(
                "outline_unsupported_transport",
                format!(
                    "Outline 配置使用了当前不支持的传输：{}（仅支持 shadowsocks）",
                    sanitize_message(kind)
                ),
            ));
        }
    } else {
        return Err(invalid("Outline 传输配置缺少 $type"));
    }
    check_prefix(map.get("prefix"), "Outline 传输配置")?;
    if map.get("plugin").is_some_and(|value| !value.is_null()) {
        return Err(outline_error(
            "outline_unsupported_transport",
            "Outline 传输配置使用了 plugin，当前不支持",
        ));
    }
    let endpoint = map
        .get("endpoint")
        .ok_or_else(|| invalid("Outline 传输配置缺少 endpoint"))?;
    let (host, port) = parse_endpoint_value(endpoint)?;
    let cipher = map
        .get("cipher")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| invalid("Outline 传输配置缺少 cipher"))?;
    validate_method(&cipher)?;
    let secret = map
        .get("secret")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("Outline 传输配置缺少 secret"))?;
    validate_password(secret)?;
    Ok(OutlineNodeConfig {
        host,
        port,
        method: cipher,
        password: Zeroizing::new(secret.to_owned()),
        udp_declared: false,
    })
}

fn parse_endpoint_value(endpoint: &Value) -> NetworkResult<(String, u16)> {
    match endpoint {
        Value::String(text) => parse_host_port(text.trim()),
        Value::Object(map) => {
            let kind = map
                .get("$type")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("Outline endpoint 缺少 $type"))?;
            if kind != "dial" {
                return Err(outline_error(
                    "outline_unsupported_transport",
                    format!(
                        "Outline 配置使用了当前不支持的端点类型：{}（支持直接地址或 dial）",
                        sanitize_message(kind)
                    ),
                ));
            }
            if map.get("dialer").is_some_and(|dialer| !dialer.is_null()) {
                return Err(outline_error(
                    "outline_unsupported_transport",
                    "Outline 配置使用了链式 dialer，当前原生运行时仅支持单跳 Shadowsocks",
                ));
            }
            let address = map
                .get("address")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("Outline dial 端点缺少 address"))?;
            parse_host_port(address.trim())
        }
        _ => Err(invalid("Outline endpoint 格式无效")),
    }
}

pub fn detect_shape(payload: &str) -> Option<OutlineConfigShape> {
    let text = strip_bom(payload);
    if text.is_empty() || text.len() > MAX_OUTLINE_CONFIG_BYTES {
        return None;
    }
    if text.to_ascii_lowercase().starts_with("ss://") {
        return Some(OutlineConfigShape::StaticLink);
    }
    let value = parse_json_or_yaml(text).ok()?;
    let root = value.as_object()?;
    if root.contains_key("proxies")
        || root.contains_key("proxy-groups")
        || root.contains_key("rules")
        || root.contains_key("mixed-port")
    {
        return None;
    }
    if root.contains_key("error") {
        return Some(OutlineConfigShape::ServiceError);
    }
    if root.contains_key("transport") {
        return Some(OutlineConfigShape::ExplicitTransport);
    }
    if root.contains_key("$type") && (root.contains_key("tcp") || root.contains_key("udp")) {
        return Some(OutlineConfigShape::ExplicitTransport);
    }
    if root.contains_key("server")
        && root.contains_key("server_port")
        && root.contains_key("method")
        && root.contains_key("password")
    {
        return Some(OutlineConfigShape::LegacyJson);
    }
    None
}

/// Static `ss://` links are handled by the URI importer; this predicate is
/// specifically for JSON/YAML configuration payloads and error configs.
pub fn looks_like_outline_config(payload: &str) -> bool {
    matches!(
        detect_shape(payload),
        Some(
            OutlineConfigShape::LegacyJson
                | OutlineConfigShape::ExplicitTransport
                | OutlineConfigShape::ServiceError
        )
    )
}

/// Dynamic configs may additionally be a single `ss://` link (Outline v1.8.1+).
pub fn looks_like_outline_payload(payload: &str) -> bool {
    detect_shape(payload).is_some()
}

pub fn analyze_payload(payload: &str) -> NetworkResult<OutlineBundle> {
    let shape = detect_shape(payload).ok_or_else(|| {
        invalid("无法识别为 Outline 配置（需要 ss://、Outline JSON 或 TunnelConfig YAML）")
    })?;
    match shape {
        OutlineConfigShape::StaticLink => {
            let parts = parse_ss_access_key(payload.trim())?;
            let config = OutlineNodeConfig {
                host: parts.host,
                port: parts.port,
                method: parts.method,
                password: parts.password,
                udp_declared: true,
            };
            Ok(OutlineBundle {
                label: parts.name,
                config,
                issues: Vec::new(),
                source: if parts.outline_flag {
                    "outline".to_owned()
                } else {
                    "subscription".to_owned()
                },
                udp_declared: true,
                detected_format: if parts.outline_flag {
                    "outline_access_key".to_owned()
                } else {
                    "ss_uri".to_owned()
                },
                feature_flags: Vec::new(),
            })
        }
        OutlineConfigShape::LegacyJson
        | OutlineConfigShape::ExplicitTransport
        | OutlineConfigShape::ServiceError => {
            let config = parse_config(payload)?;
            let udp_declared = config.udp_declared;
            let mut issues = Vec::new();
            if !udp_declared {
                issues.push(ConfigIssue {
                    severity: IssueSeverity::Warning,
                    code: "outline_udp_not_declared".to_owned(),
                    field: "udp".to_owned(),
                    message: "Outline 配置未声明 UDP 传输；UDP 将尝试使用 TCP 同一端点".to_owned(),
                    related_id: None,
                });
            }
            let detected_format = if payload.trim_start().starts_with('{') {
                "outline_json".to_owned()
            } else {
                "outline_yaml".to_owned()
            };
            Ok(OutlineBundle {
                label: None,
                config,
                issues,
                source: "outline".to_owned(),
                udp_declared,
                detected_format,
                feature_flags: Vec::new(),
            })
        }
    }
}

fn sanitize_url_input(input: &str) -> NetworkResult<&str> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_DYNAMIC_URL_LEN {
        return Err(invalid("Outline 动态 Access Key URL 为空或过长"));
    }
    if trimmed
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(invalid("Outline 动态 Access Key URL 包含非法字符"));
    }
    Ok(trimmed)
}

pub fn resolve_dynamic_url(input: &str) -> NetworkResult<OutlineDynamicSource> {
    let trimmed = sanitize_url_input(input)?;
    let lower = trimmed.to_ascii_lowercase();
    let https_url = if lower.starts_with("ssconf://") {
        let rest = &trimmed[9..];
        if rest.is_empty() || rest.starts_with('/') {
            return Err(invalid("ssconf:// 链接缺少主机名"));
        }
        format!("https://{rest}")
    } else if lower.starts_with("https://") {
        trimmed.to_owned()
    } else if lower.starts_with("http://") {
        return Err(outline_error(
            "outline_https_required",
            "Outline 动态 Access Key 必须使用 HTTPS（ssconf:// 会自动替换为 HTTPS）",
        ));
    } else {
        return Err(outline_error(
            "outline_invalid_url",
            "Outline 动态 Access Key 必须使用 ssconf:// 或 https://",
        ));
    };
    if https_url.len() > MAX_DYNAMIC_URL_LEN {
        return Err(invalid("Outline 动态 Access Key URL 过长"));
    }
    let mut parsed =
        url::Url::parse(&https_url).map_err(|_| invalid("Outline 动态 Access Key URL 格式无效"))?;
    if parsed.scheme() != "https" {
        return Err(outline_error(
            "outline_https_required",
            "Outline 动态 Access Key 必须使用 HTTPS",
        ));
    }
    let host = parsed
        .host_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("Outline 动态 Access Key URL 缺少主机名"))?
        .to_owned();
    if parsed.port() == Some(0) {
        return Err(invalid("Outline 动态 Access Key URL 端口无效"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(invalid(
            "Outline 动态 Access Key URL 不允许包含用户名或密码",
        ));
    }
    let name = match parsed.fragment() {
        Some(raw) if !raw.is_empty() => {
            let decoded = percent_decode_strict(raw)?;
            if decoded.chars().any(char::is_control) {
                return Err(invalid("Outline 动态 Access Key 名称包含控制字符"));
            }
            sanitize_name(&decoded)
        }
        _ => None,
    };
    let source_label = match parsed.port() {
        Some(port) => format!("Outline · {host}:{port}"),
        None => format!("Outline · {host}"),
    };
    parsed.set_fragment(None);
    let fetch_url = parsed.to_string();
    Ok(OutlineDynamicSource {
        fetch_url,
        name,
        source_label,
    })
}

pub async fn fetch_config(fetch_url: &str) -> NetworkResult<FetchedOutlineConfig> {
    let url = sanitize_url_input(fetch_url)?;
    let parsed = url::Url::parse(url).map_err(|_| invalid("Outline 动态配置 URL 格式无效"))?;
    match parsed.scheme() {
        "https" => {}
        "http" => {
            return Err(outline_error(
                "outline_https_required",
                "Outline 动态配置必须通过 HTTPS 获取",
            ))
        }
        _ => {
            return Err(outline_error(
                "outline_invalid_url",
                "Outline 动态配置地址必须已经解析为 https:// URL",
            ))
        }
    }
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= OUTLINE_MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() != "https" {
            attempt.error("redirect must stay on https")
        } else {
            attempt.follow()
        }
    });
    let client = reqwest::Client::builder()
        .timeout(OUTLINE_FETCH_TIMEOUT)
        .connect_timeout(OUTLINE_CONNECT_TIMEOUT)
        .redirect(policy)
        .user_agent("MuxLayer-Outline/2.0")
        .build()
        .map_err(|error| {
            NetworkError::with_detail(
                "outline_client_failed",
                "无法初始化 Outline 配置请求",
                error.without_url().to_string(),
            )
        })?;
    let response = client.get(url).send().await.map_err(|error| {
        let sanitized = error.without_url();
        NetworkError::with_detail(
            "outline_fetch_failed",
            "获取 Outline 动态配置失败",
            format!("{sanitized}；未更新本地节点，保留上一份有效配置"),
        )
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(NetworkError::with_detail(
            "outline_http_error",
            format!("Outline 配置服务器返回 HTTP {status}"),
            "未更新本地节点，保留上一份有效配置",
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length as usize > MAX_OUTLINE_CONFIG_BYTES)
    {
        return Err(invalid("Outline 配置内容超过 64KiB 上限"));
    }
    let mut response = response;
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        let sanitized = error.without_url();
        NetworkError::with_detail(
            "outline_fetch_failed",
            "读取 Outline 动态配置失败",
            format!("{sanitized}；未更新本地节点，保留上一份有效配置"),
        )
    })? {
        if bytes.len() + chunk.len() > MAX_OUTLINE_CONFIG_BYTES {
            return Err(invalid("Outline 配置内容超过 64KiB 上限"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let payload =
        String::from_utf8(bytes).map_err(|_| invalid("Outline 配置内容不是有效的 UTF-8 文本"))?;
    Ok(FetchedOutlineConfig { payload })
}

pub fn sanitize_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|character| !character.is_control())
        .collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_OUTLINE_NAME_LEN).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_std(value: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(value)
    }

    fn encode_urlsafe_nopad(value: &str) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value)
    }

    #[test]
    fn parses_static_sip002_and_legacy_access_keys() {
        let key = parse_ss_access_key(&format!(
            "ss://{}@outline.example.com:8388/?outline=1",
            encode_urlsafe_nopad("chacha20-ietf-poly1305:test-password")
        ))
        .unwrap();
        assert_eq!(key.method, "chacha20-ietf-poly1305");
        assert_eq!(key.host, "outline.example.com");
        assert_eq!(key.port, 8388);
        assert_eq!(key.password.as_str(), "test-password");
        assert!(key.outline_flag);
        assert!(!format!("{key:?}").contains("test-password"));

        let with_name = parse_ss_access_key(&format!(
            "ss://{}@outline.example:8388#%E5%AE%B6%E5%BA%AD%E8%8A%82%E7%82%B9",
            encode_std("aes-256-gcm:p@ss:word")
        ))
        .unwrap();
        assert_eq!(with_name.method, "aes-256-gcm");
        assert_eq!(with_name.password.as_str(), "p@ss:word");
        assert_eq!(with_name.name.as_deref(), Some("家庭节点"));
        assert!(!with_name.outline_flag);

        let plain =
            parse_ss_access_key("ss://aes-128-gcm:pass%3Aword@outline.example:8388#Plain").unwrap();
        assert_eq!(plain.password.as_str(), "pass:word");
        assert_eq!(plain.name.as_deref(), Some("Plain"));

        let legacy = parse_ss_access_key(&format!(
            "ss://{}",
            encode_std("chacha20-ietf-poly1305:legacy-pass@outline.example:8388")
        ))
        .unwrap();
        assert_eq!(legacy.host, "outline.example");
        assert_eq!(legacy.port, 8388);
        assert_eq!(legacy.password.as_str(), "legacy-pass");

        let ipv6 = parse_ss_access_key(&format!(
            "ss://{}@[2001:db8::1]:443#v6",
            encode_std("aes-128-gcm:v6pass")
        ))
        .unwrap();
        assert_eq!(ipv6.host, "2001:db8::1");
        assert_eq!(ipv6.port, 443);

        // URL-safe base64 input with real `-`/`_` characters must decode.
        let raw = "aes-256-gcm:\u{00fb}\u{00ff}??";
        let encoded = encode_urlsafe_nopad(raw);
        assert!(encoded.contains('-') || encoded.contains('_'));
        let decoded = parse_ss_access_key(&format!("ss://{encoded}@h.example:443")).unwrap();
        assert_eq!(decoded.password.as_str(), "\u{00fb}\u{00ff}??");
    }

    #[test]
    fn static_key_accepts_extra_and_2022_aead_ciphers() {
        let key128 = base64::engine::general_purpose::STANDARD.encode([7u8; 16]);
        for (method, password) in [
            ("xchacha20-ietf-poly1305", "secret-value".to_owned()),
            ("2022-blake3-aes-128-gcm", key128.clone()),
            (
                "2022-blake3-aes-256-gcm",
                base64::engine::general_purpose::STANDARD.encode([9u8; 32]),
            ),
            (
                "2022-blake3-chacha20-poly1305",
                base64::engine::general_purpose::STANDARD.encode([9u8; 32]),
            ),
        ] {
            let parsed = parse_ss_access_key(&format!(
                "ss://{}@outline.example:8388#Node",
                encode_std(&format!("{method}:{password}"))
            ))
            .unwrap();
            assert_eq!(parsed.method, method);
            assert_eq!(parsed.password.as_str(), password);
        }
    }

    #[test]
    fn static_key_rejects_plugins_unknown_parameters_and_unsupported_ciphers() {
        let plugin = parse_ss_access_key(&format!(
            "ss://{}@outline.example:8388/?plugin=obfs-local%3Bobfs%3Dhttp#Node",
            encode_std("chacha20-ietf-poly1305:secret-value")
        ))
        .unwrap_err();
        assert_eq!(plugin.code, "outline_unsupported_transport");
        assert!(plugin.message.contains("plugin"));
        assert!(!format!("{plugin:?}").contains("secret-value"));

        let unknown = parse_ss_access_key(&format!(
            "ss://{}@outline.example:8388?udp=true",
            encode_std("chacha20-ietf-poly1305:secret-value")
        ))
        .unwrap_err();
        assert_eq!(unknown.code, "outline_unsupported_transport");
        assert!(unknown.message.contains("udp"));

        let cipher = parse_ss_access_key(&format!(
            "ss://{}@outline.example:8388",
            encode_std("aes-256-cfb:secret-value")
        ))
        .unwrap_err();
        assert_eq!(cipher.code, "outline_unsupported_cipher");
        assert!(cipher.message.contains("aes-256-cfb"));
        assert!(!cipher.message.contains("secret-value"));

        assert!(parse_ss_access_key("https://outline.example:8388").is_err());
        assert!(parse_ss_access_key("ss://not-base64").is_err());
        assert!(parse_ss_access_key(&format!(
            "ss://{}@outline.example:0",
            encode_std("aes-128-gcm:x")
        ))
        .is_err());
    }

    #[test]
    fn parses_legacy_json_and_link_configs_and_reports_unsupported_features() {
        let config = parse_config(
            r#"{"server":"outline-server.example.com","server_port":8388,"password":"pw","method":"chacha20-ietf-poly1305"}"#,
        )
        .unwrap();
        assert_eq!(config.host, "outline-server.example.com");
        assert_eq!(config.port, 8388);
        assert_eq!(config.method, "chacha20-ietf-poly1305");
        assert_eq!(config.password.as_str(), "pw");
        assert!(!format!("{config:?}").contains("pw"));

        let string_port = parse_config(
            r#"{"server":"h.example","server_port":"8388","password":"pw","method":"aes-128-gcm"}"#,
        )
        .unwrap();
        assert_eq!(string_port.port, 8388);

        let prefix = parse_config(
            r#"{"server":"h.example","server_port":8388,"password":"pw","method":"aes-128-gcm","prefix":"POST "}"#,
        )
        .unwrap_err();
        assert_eq!(prefix.code, "outline_unsupported_prefix");
        assert!(prefix.message.contains("Prefix"));

        let service_error = parse_config(
            r#"{"error":{"message":"Quota exceeded","details":"Used 100GB out of 100GB"}}"#,
        )
        .unwrap_err();
        assert_eq!(service_error.code, "outline_service_error");
        assert!(service_error.message.contains("Quota exceeded"));

        let websocket = parse_config(
            r#"{"transport":{"$type":"tcpudp","tcp":{"$type":"shadowsocks","endpoint":{"$type":"websocket","url":"wss://example.com/secret"},"cipher":"aes-128-gcm","secret":"pw"}}}"#,
        )
        .unwrap_err();
        assert_eq!(websocket.code, "outline_unsupported_transport");
        assert!(websocket.message.contains("websocket"));
        assert!(!format!("{websocket:?}").contains("pw"));

        let link = parse_config(&format!(
            "ss://{}@outline.example:8388/?outline=1",
            encode_std("chacha20-ietf-poly1305:pw")
        ))
        .unwrap();
        assert_eq!(link.host, "outline.example");
    }

    #[test]
    fn parses_explicit_yaml_tunnel_config_and_rejects_split_or_nested_transports() {
        let shared = r#"
transport:
  $type: tcpudp
  tcp:
    <<: &shared
      $type: shadowsocks
      endpoint: outline-server.example.com:8388
      cipher: chacha20-ietf-poly1305
      secret: example-secret
  udp: *shared
"#;
        let config = parse_config(shared).unwrap();
        assert_eq!(config.host, "outline-server.example.com");
        assert_eq!(config.port, 8388);
        assert_eq!(config.password.as_str(), "example-secret");
        assert!(config.udp_declared);

        let tcp_only = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint: outline-server.example.com:8388
    cipher: aes-256-gcm
    secret: example-secret
"#;
        let config = parse_config(tcp_only).unwrap();
        assert!(!config.udp_declared);

        let dial = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint:
      $type: dial
      address: outline-server.example.com:8388
    cipher: aes-128-gcm
    secret: example-secret
"#;
        assert_eq!(parse_config(dial).unwrap().port, 8388);

        let split = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint: a.example.com:8388
    cipher: aes-256-gcm
    secret: same
  udp:
    $type: shadowsocks
    endpoint: b.example.com:8388
    cipher: aes-256-gcm
    secret: same
"#;
        assert_eq!(
            parse_config(split).unwrap_err().code,
            "outline_unsupported_split_udp"
        );

        let websocket = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint:
      $type: websocket
      url: wss://legendary.example/SECRET_PATH/tcp
    cipher: chacha20-ietf-poly1305
    secret: SS_SECRET
"#;
        let error = parse_config(websocket).unwrap_err();
        assert_eq!(error.code, "outline_unsupported_transport");
        assert!(error.message.contains("websocket"));
        assert!(!error.message.contains("SECRET_PATH"));

        let first_supported = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint:
      $type: first-supported
      options:
        - a.example.com:8388
    cipher: chacha20-ietf-poly1305
    secret: SS_SECRET
"#;
        assert_eq!(
            parse_config(first_supported).unwrap_err().code,
            "outline_unsupported_transport"
        );

        let prefix = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint: outline-server.example.com:8388
    cipher: chacha20-ietf-poly1305
    secret: example-secret
    prefix: "POST "
"#;
        assert_eq!(
            parse_config(prefix).unwrap_err().code,
            "outline_unsupported_prefix"
        );
    }

    #[test]
    fn rejects_oversized_or_deeply_nested_configs() {
        let huge = format!(
            "{{\"server\":\"h.example\",\"server_port\":8388,\"method\":\"aes-128-gcm\",\"password\":\"{}\"}}",
            "x".repeat(MAX_OUTLINE_CONFIG_BYTES)
        );
        assert_eq!(
            parse_config(&huge).unwrap_err().code,
            "outline_invalid_config"
        );

        let mut deep = String::new();
        for _ in 0..40 {
            deep.push_str("{\"a\":");
        }
        deep.push('1');
        for _ in 0..40 {
            deep.push('}');
        }
        assert!(parse_config(&deep).is_err());
    }

    #[test]
    fn dynamic_url_normalizes_ssconf_and_never_exposes_path_in_labels() {
        let source =
            resolve_dynamic_url("ssconf://keys.example.com/a1b2c3d4e5f6.yml#My%20Server").unwrap();
        assert_eq!(
            source.fetch_url,
            "https://keys.example.com/a1b2c3d4e5f6.yml"
        );
        assert_eq!(source.name.as_deref(), Some("My Server"));
        assert_eq!(source.source_label, "Outline · keys.example.com");
        assert!(!source.source_label.contains("a1b2c3d4e5f6"));
        assert!(!format!("{source:?}").contains("a1b2c3d4e5f6"));

        let https =
            resolve_dynamic_url("https://keys.example.com/path/config.json?token=secret").unwrap();
        assert_eq!(
            https.fetch_url,
            "https://keys.example.com/path/config.json?token=secret"
        );
        assert_eq!(https.source_label, "Outline · keys.example.com");
        assert_eq!(https.name, None);
        assert!(!format!("{https:?}").contains("token=secret"));

        let with_port = resolve_dynamic_url("ssconf://keys.example.com:8443/path#Edge").unwrap();
        assert_eq!(with_port.fetch_url, "https://keys.example.com:8443/path");
        assert_eq!(with_port.source_label, "Outline · keys.example.com:8443");

        assert_eq!(
            resolve_dynamic_url("http://keys.example.com/config")
                .unwrap_err()
                .code,
            "outline_https_required"
        );
        assert!(resolve_dynamic_url("ssconf:///only-path").is_err());
        assert!(resolve_dynamic_url("ssconf://keys.example.com/path#%0Aevil").is_err());
        assert!(resolve_dynamic_url(&format!(
            "ssconf://keys.example.com/{}",
            "a".repeat(MAX_DYNAMIC_URL_LEN)
        ))
        .is_err());
    }

    #[test]
    fn payload_detection_is_conservative() {
        assert!(looks_like_outline_config(
            r#"{"server":"h","server_port":1,"method":"aes-128-gcm","password":"p"}"#
        ));
        assert!(looks_like_outline_config(
            "transport:\n  $type: tcpudp\n  tcp:\n    $type: shadowsocks\n"
        ));
        assert!(looks_like_outline_config(
            r#"{"error":{"message":"expired"}}"#
        ));
        assert!(!looks_like_outline_config("proxies:\n  - name: a\n"));
        assert!(!looks_like_outline_config("hello world"));
        assert!(!looks_like_outline_config(
            r#"{"outbounds":[{"type":"shadowsocks"}]}"#
        ));

        assert_eq!(
            detect_shape("transport:\n  $type: tcpudp\n"),
            Some(OutlineConfigShape::ExplicitTransport)
        );
        assert_eq!(
            detect_shape(r#"{"error":{"message":"x"}}"#),
            Some(OutlineConfigShape::ServiceError)
        );
        assert_eq!(
            detect_shape(&format!("ss://{}@h.example:1", encode_std("aes-128-gcm:p"))),
            Some(OutlineConfigShape::StaticLink)
        );
        assert_eq!(detect_shape("proxies: []"), None);
    }

    #[tokio::test]
    async fn fetch_requires_https_and_never_leaks_the_url_in_errors() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            // Plaintext server: a TLS handshake against it must fail.
            let _ = listener.accept().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        let error = fetch_config(&format!(
            "https://127.0.0.1:{port}/super-secret-token/config.json"
        ))
        .await
        .unwrap_err();
        assert!(!format!("{error:?}").contains("super-secret-token"));
        task.abort();

        let error = fetch_config("http://example.com/config").await.unwrap_err();
        assert_eq!(error.code, "outline_https_required");
        let error = fetch_config("ssconf://example.com/config")
            .await
            .unwrap_err();
        assert_eq!(error.code, "outline_invalid_url");
    }
}
