//! Subscription and single-node import parsing.
//!
//! Supported inputs are the node protocols MeshVia can actually carry:
//! HTTP CONNECT, SOCKS5 and Shadowsocks v1 AEAD. Clash/Mihomo YAML is parsed
//! only for the subset that maps one-to-one onto these protocols. Everything
//! else is reported as unsupported with a reason; it is never silently
//! imported as a different protocol. Passwords stay in memory and are
//! redacted from Debug output and previews.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use zeroize::Zeroizing;

use meshvia_types::{ErrorCode, MeshError};

use crate::access_key;
use crate::proxy::ProxyTarget;
use crate::shadowsocks::ShadowsocksClient;
use crate::snapshot::ProxyEndpoint;

pub const MAX_SUBSCRIPTION_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_SUBSCRIPTION_NODES: usize = 256;
const MAX_UNSUPPORTED: usize = 256;
const MAX_LABEL_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionFormat {
    ClashYaml,
    UriList,
    Base64UriList,
}

impl SubscriptionFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClashYaml => "clash_yaml",
            Self::UriList => "uri_list",
            Self::Base64UriList => "base64_uri_list",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionNodeKind {
    HttpConnect,
    Socks5,
    Shadowsocks,
}

impl SubscriptionNodeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HttpConnect => "http_connect",
            Self::Socks5 => "socks5",
            Self::Shadowsocks => "shadowsocks",
        }
    }
}

#[derive(Clone)]
pub struct ParsedNode {
    pub label: String,
    pub kind: SubscriptionNodeKind,
    pub endpoint: ProxyEndpoint,
    pub method: Option<String>,
    pub username: Option<String>,
    password: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for ParsedNode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ParsedNode")
            .field("label", &self.label)
            .field("kind", &self.kind)
            .field("endpoint", &self.endpoint)
            .field("method", &self.method)
            .field("has_credentials", &self.username.is_some())
            .finish_non_exhaustive()
    }
}

impl ParsedNode {
    pub fn password(&self) -> Option<&str> {
        self.password.as_ref().map(|password| password.as_str())
    }

    pub fn has_credentials(&self) -> bool {
        self.username.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnsupportedSubscriptionNode {
    pub name: String,
    pub reason: String,
    /// 1-based source line when one exists; otherwise `None` for a whole
    /// entry that could not be attributed to a single line.
    pub line: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct ParsedSubscription {
    pub format: SubscriptionFormat,
    pub nodes: Vec<ParsedNode>,
    pub unsupported: Vec<UnsupportedSubscriptionNode>,
}

pub fn parse_subscription(input: &str) -> Result<ParsedSubscription, MeshError> {
    if input.trim().is_empty() {
        return Err(invalid("订阅内容为空"));
    }
    if input.len() > MAX_SUBSCRIPTION_BYTES {
        return Err(invalid("订阅内容超过 2 MiB 上限"));
    }
    if looks_like_clash_yaml(input) {
        return parse_clash_yaml(input);
    }
    if let Some(decoded) = decode_base64(input) {
        if decoded.contains("://") {
            return Ok(parse_uri_lines(&decoded, SubscriptionFormat::Base64UriList));
        }
    }
    let parsed = parse_uri_lines(input, SubscriptionFormat::UriList);
    if parsed.nodes.is_empty() && parsed.unsupported.is_empty() {
        return Err(invalid("订阅内容中没有可识别的节点"));
    }
    Ok(parsed)
}

/// Parse one importable node URI. Unsupported protocols are explicit errors;
/// they are never converted to another protocol.
pub fn parse_node_link(link: &str) -> Result<ParsedNode, MeshError> {
    let link = link.trim();
    if link.is_empty() || link.len() > 4096 {
        return Err(invalid("节点链接为空或过长"));
    }
    let scheme = link
        .split_once("://")
        .map(|(scheme, _)| scheme.to_ascii_lowercase())
        .ok_or_else(|| invalid("节点链接缺少协议前缀"))?;
    match scheme.as_str() {
        "ss" => parse_ss_link(link),
        "http" | "https" | "socks5" | "socks5h" | "socks" => parse_host_port_link(link),
        other => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            format!("暂不支持 {other} 节点"),
        )),
    }
}

fn looks_like_clash_yaml(input: &str) -> bool {
    input
        .lines()
        .any(|line| line.trim_start().starts_with("proxies:"))
}

fn decode_base64(input: &str) -> Option<String> {
    let compact: String = input
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    if compact.len() < 8 || compact.len() > MAX_SUBSCRIPTION_BYTES * 2 {
        return None;
    }
    use base64::Engine;
    let engines = [
        base64::engine::general_purpose::STANDARD,
        base64::engine::general_purpose::STANDARD_NO_PAD,
        base64::engine::general_purpose::URL_SAFE,
        base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ];
    for engine in engines {
        if let Ok(bytes) = engine.decode(compact.as_bytes()) {
            if bytes.len() > MAX_SUBSCRIPTION_BYTES {
                return None;
            }
            if let Ok(text) = String::from_utf8(bytes) {
                if text.contains("://") {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn parse_uri_lines(input: &str, format: SubscriptionFormat) -> ParsedSubscription {
    let mut parsed = ParsedSubscription {
        format,
        nodes: Vec::new(),
        unsupported: Vec::new(),
    };
    for (index, line) in input.lines().enumerate() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("//")
            || !line.contains("://")
        {
            continue;
        }
        // Tolerate several nodes on one line (some providers emit that).
        for token in line
            .split_whitespace()
            .filter(|token| token.contains("://"))
        {
            push_parsed_node(
                &mut parsed,
                parse_node_link(token).map_err(|error| {
                    error
                        .context
                        .unwrap_or_else(|| error.code.name().to_owned())
                }),
                sanitize_label("", token),
                Some(index + 1),
            );
        }
        if parsed.nodes.len() > MAX_SUBSCRIPTION_NODES {
            break;
        }
    }
    finish(parsed)
}

fn parse_ss_link(link: &str) -> Result<ParsedNode, MeshError> {
    if let Some(query) = link.split_once('?').map(|(_, query)| query) {
        let query = query.split('#').next().unwrap_or(query);
        let unsupported = query.split('&').any(|pair| {
            let key = pair.split_once('=').map(|(key, _)| key).unwrap_or(pair);
            !matches!(key.to_ascii_lowercase().as_str(), "outline")
        });
        if unsupported {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "Shadowsocks 插件或额外参数暂不支持",
            ));
        }
    }
    let key = access_key::parse(link)?;
    let endpoint = key.endpoint();
    let label = sanitize_label(
        key.name.as_deref().unwrap_or_default(),
        &format!("Shadowsocks {}", endpoint.label()),
    );
    // The client validates the exact cipher set and key material MeshVia can
    // actually use. Parsing a cipher name alone is not compatibility evidence.
    ShadowsocksClient::new(
        &endpoint,
        &key.method,
        key.password(),
        Duration::from_secs(1),
    )
    .map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            error
                .context
                .unwrap_or_else(|| format!("Shadowsocks 加密方式 {} 不受支持", key.method)),
        )
    })?;
    Ok(ParsedNode {
        label,
        kind: SubscriptionNodeKind::Shadowsocks,
        endpoint,
        method: Some(key.method.clone()),
        username: None,
        password: Some(Zeroizing::new(key.password().to_owned())),
    })
}

fn parse_host_port_link(link: &str) -> Result<ParsedNode, MeshError> {
    let (body, fragment) = link.split_once('#').unwrap_or((link, ""));
    let (body, query) = body.split_once('?').unwrap_or((body, ""));
    if !query.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "带查询参数的代理链接暂不支持",
        ));
    }
    let (scheme, rest) = body
        .split_once("://")
        .ok_or_else(|| invalid("节点链接缺少协议前缀"))?;
    let scheme = scheme.to_ascii_lowercase();
    let (kind, label_prefix) = match scheme.as_str() {
        "http" => (SubscriptionNodeKind::HttpConnect, "HTTP CONNECT"),
        "https" => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "TLS 包装的 HTTP 代理暂不支持",
            ))
        }
        "socks5" | "socks5h" | "socks" => (SubscriptionNodeKind::Socks5, "SOCKS5"),
        other => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                format!("暂不支持 {other} 节点"),
            ))
        }
    };
    let (credentials, authority) = match rest.rsplit_once('@') {
        Some((userinfo, authority)) => (Some(userinfo), authority),
        None => (None, rest),
    };
    let authority = authority.trim_end_matches('/');
    if authority.contains('/') {
        return Err(invalid("代理节点链接不能包含路径"));
    }
    let (host, port) = split_authority(authority)?;
    let endpoint = ProxyEndpoint { host, port };
    ProxyTarget::new(endpoint.host.as_str(), endpoint.port)?;
    let (username, password) = match credentials {
        Some(userinfo) => {
            let userinfo = percent_decode(userinfo)
                .ok_or_else(|| invalid("代理用户名或密码不是有效的百分号编码"))?;
            let (username, password) = userinfo.split_once(':').unwrap_or((&userinfo, ""));
            if username.is_empty()
                || username.len() > 255
                || username.chars().any(char::is_control)
                || username.contains(':')
            {
                return Err(invalid("代理用户名无效"));
            }
            if password.len() > 1024 || password.chars().any(char::is_control) {
                return Err(invalid("代理密码无效"));
            }
            (
                Some(username.to_owned()),
                Some(Zeroizing::new(password.to_owned())),
            )
        }
        None => (None, None),
    };
    let fallback = format!("{label_prefix} {}", endpoint.label());
    let name = percent_decode(fragment).unwrap_or_default();
    Ok(ParsedNode {
        label: sanitize_label(&name, &fallback),
        kind,
        endpoint,
        method: None,
        username,
        password,
    })
}

fn split_authority(authority: &str) -> Result<(String, u16), MeshError> {
    let authority = authority.trim().trim_end_matches('/');
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| invalid("节点 IPv6 地址无效"))?;
        let port = tail
            .strip_prefix(':')
            .and_then(|port| port.parse::<u16>().ok())
            .ok_or_else(|| invalid("节点端口无效"))?;
        (host.to_owned(), port)
    } else {
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| invalid("节点缺少端口"))?;
        let port = port.parse::<u16>().map_err(|_| invalid("节点端口无效"))?;
        (host.to_owned(), port)
    };
    if host.is_empty()
        || host.len() > 253
        || port == 0
        || host.chars().any(char::is_control)
        || host.chars().any(char::is_whitespace)
    {
        return Err(invalid("节点地址无效"));
    }
    Ok((host, port))
}

fn parse_clash_yaml(input: &str) -> Result<ParsedSubscription, MeshError> {
    let mut entries: Vec<YamlEntry> = Vec::new();
    let mut in_proxies = false;
    let mut current: Option<YamlEntry> = None;
    let mut list_indent = 0usize;
    for (index, line) in input.lines().enumerate() {
        let line_number = index + 1;
        let without_comment = strip_yaml_comment(line);
        if without_comment.trim().is_empty() {
            continue;
        }
        let indent = without_comment.len() - without_comment.trim_start().len();
        let trimmed = without_comment.trim_start();
        if !in_proxies {
            if indent == 0 && trimmed.starts_with("proxies:") {
                in_proxies = true;
                list_indent = indent;
                let rest = trimmed.trim_start_matches("proxies:").trim();
                if !rest.is_empty() && rest != "[]" && rest.starts_with('[') {
                    // Very small inline list: parse below as a single item.
                    entries.push(YamlEntry::inline(rest, line_number));
                }
            }
            continue;
        }
        // The next top-level key ends the proxies block.
        if indent <= list_indent && !trimmed.starts_with('-') {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix('-') {
            if indent <= list_indent + 2 {
                if let Some(previous) = current.take() {
                    entries.push(previous);
                }
                let mut entry = YamlEntry::new(line_number);
                let rest = rest.trim();
                if rest.starts_with('{') {
                    if let Some(mapping) = parse_flow_mapping(rest) {
                        entry.values.extend(mapping);
                    }
                } else if !rest.is_empty() {
                    entry.parse_pair(rest);
                }
                current = Some(entry);
                continue;
            }
        }
        if let Some(entry) = current.as_mut() {
            if trimmed.starts_with('{') {
                if let Some(mapping) = parse_flow_mapping(trimmed) {
                    entry.values.extend(mapping);
                }
            } else {
                entry.parse_pair(trimmed);
            }
        }
    }
    if let Some(entry) = current {
        entries.push(entry);
    }
    if !in_proxies {
        return Err(invalid("订阅不是可识别的 Clash/Mihomo YAML"));
    }
    if entries.is_empty() {
        return Err(invalid("订阅的 proxies 列表为空"));
    }
    let mut parsed = ParsedSubscription {
        format: SubscriptionFormat::ClashYaml,
        nodes: Vec::new(),
        unsupported: Vec::new(),
    };
    let total = entries.len();
    for entry in entries {
        let values = entry.values;
        let type_name = values
            .get("type")
            .map(|value| value.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let name = values
            .get("name")
            .cloned()
            .unwrap_or_else(|| format!("第 {total} 个条目"));
        let label = sanitize_label(&name, &format!("节点 {}", entry.line));
        let outcome = parse_clash_entry(&values, &type_name);
        push_parsed_node(&mut parsed, outcome, label, Some(entry.line));
        if parsed.nodes.len() > MAX_SUBSCRIPTION_NODES {
            break;
        }
    }
    Ok(finish(parsed))
}

struct YamlEntry {
    line: usize,
    values: BTreeMap<String, String>,
}

impl YamlEntry {
    fn new(line: usize) -> Self {
        Self {
            line,
            values: BTreeMap::new(),
        }
    }

    fn inline(text: &str, line: usize) -> Self {
        let mut entry = Self::new(line);
        let text = text.trim();
        if let Some(mapping) = parse_flow_mapping(text) {
            entry.values.extend(mapping);
        }
        entry
    }

    fn parse_pair(&mut self, text: &str) {
        if let Some((key, value)) = split_yaml_pair(text) {
            let key = key.trim().to_ascii_lowercase();
            if !key.is_empty() {
                self.values.insert(key, unquote_yaml_value(value.trim()));
            }
        }
    }
}

fn parse_clash_entry(
    values: &BTreeMap<String, String>,
    type_name: &str,
) -> Result<ParsedNode, String> {
    let kind = match type_name {
        "ss" | "shadowsocks" => SubscriptionNodeKind::Shadowsocks,
        "socks5" | "socks" => SubscriptionNodeKind::Socks5,
        "http" => SubscriptionNodeKind::HttpConnect,
        "" => return Err("缺少 type 字段".to_owned()),
        other => return Err(format!("暂不支持协议 {other}")),
    };
    if truthy(values.get("tls")) && !matches!(kind, SubscriptionNodeKind::Shadowsocks) {
        return Err("TLS 包装的代理暂不支持".to_owned());
    }
    if values
        .get("plugin")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("Shadowsocks 插件暂不支持".to_owned());
    }
    if values
        .get("dialer-proxy")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("代理链/dialer-proxy 暂不支持".to_owned());
    }
    let host = values
        .get("server")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "缺少 server 字段".to_owned())?;
    if host.chars().any(char::is_control) || host.chars().any(char::is_whitespace) {
        return Err("server 字段无效".to_owned());
    }
    let port = values
        .get("port")
        .ok_or_else(|| "缺少 port 字段".to_owned())?
        .trim()
        .parse::<u16>()
        .map_err(|_| "port 字段无效".to_owned())?;
    let endpoint = ProxyEndpoint { host, port };
    ProxyTarget::new(endpoint.host.as_str(), endpoint.port)
        .map_err(|_| "节点地址无效".to_owned())?;
    let fallback = format!(
        "{} {}",
        match kind {
            SubscriptionNodeKind::HttpConnect => "HTTP CONNECT",
            SubscriptionNodeKind::Socks5 => "SOCKS5",
            SubscriptionNodeKind::Shadowsocks => "Shadowsocks",
        },
        endpoint.label()
    );
    let name = sanitize_label(
        values.get("name").map(String::as_str).unwrap_or_default(),
        &fallback,
    );
    let (method, username, password) = match kind {
        SubscriptionNodeKind::Shadowsocks => {
            let method = values
                .get("cipher")
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Shadowsocks 节点缺少 cipher".to_owned())?;
            let password = values.get("password").cloned().unwrap_or_default();
            if password.is_empty() {
                return Err("Shadowsocks 节点缺少 password".to_owned());
            }
            ShadowsocksClient::new(&endpoint, &method, &password, Duration::from_secs(1)).map_err(
                |error| {
                    error
                        .context
                        .unwrap_or_else(|| format!("Shadowsocks 加密方式 {method} 不受支持"))
                },
            )?;
            (Some(method), None, Some(Zeroizing::new(password)))
        }
        SubscriptionNodeKind::HttpConnect | SubscriptionNodeKind::Socks5 => {
            let username = values
                .get("username")
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
            let password = values.get("password").cloned().unwrap_or_default();
            if let Some(username) = &username {
                if username.len() > 255
                    || username.chars().any(char::is_control)
                    || username.contains(':')
                {
                    return Err("username 字段无效".to_owned());
                }
                if password.len() > 1024 || password.chars().any(char::is_control) {
                    return Err("password 字段无效".to_owned());
                }
            } else if !password.is_empty() {
                return Err("password 缺少对应用户名".to_owned());
            }
            (
                None,
                username.clone(),
                username.as_ref().map(|_| Zeroizing::new(password)),
            )
        }
    };
    Ok(ParsedNode {
        label: name,
        kind,
        endpoint,
        method,
        username,
        password,
    })
}

fn truthy(value: Option<&String>) -> bool {
    value
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "true" | "yes" | "on" | "1"
            )
        })
        .unwrap_or(false)
}

fn push_parsed_node(
    parsed: &mut ParsedSubscription,
    outcome: Result<ParsedNode, impl Into<String>>,
    fallback_label: String,
    line: Option<usize>,
) {
    match outcome {
        Ok(node) => {
            if parsed.nodes.len() >= MAX_SUBSCRIPTION_NODES {
                push_unsupported(
                    parsed,
                    fallback_label,
                    format!("订阅节点超过 {MAX_SUBSCRIPTION_NODES} 上限"),
                    line,
                );
                return;
            }
            let duplicate = parsed.nodes.iter().any(|existing| {
                existing.kind == node.kind
                    && existing
                        .endpoint
                        .host
                        .eq_ignore_ascii_case(&node.endpoint.host)
                    && existing.endpoint.port == node.endpoint.port
            });
            if duplicate {
                push_unsupported(
                    parsed,
                    fallback_label,
                    "订阅内存在同协议同端点的重复节点".to_owned(),
                    line,
                );
            } else {
                parsed.nodes.push(node);
            }
        }
        Err(reason) => push_unsupported(parsed, fallback_label, reason.into(), line),
    }
}

fn push_unsupported(
    parsed: &mut ParsedSubscription,
    name: String,
    reason: String,
    line: Option<usize>,
) {
    if parsed.unsupported.len() >= MAX_UNSUPPORTED {
        return;
    }
    parsed.unsupported.push(UnsupportedSubscriptionNode {
        name: sanitize_label(&name, "未命名条目"),
        reason: sanitize_reason(&reason),
        line,
    });
}

fn finish(mut parsed: ParsedSubscription) -> ParsedSubscription {
    if parsed.nodes.len() > MAX_SUBSCRIPTION_NODES {
        parsed.nodes.truncate(MAX_SUBSCRIPTION_NODES);
    }
    parsed
}

fn sanitize_label(value: &str, fallback: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_LABEL_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        fallback.chars().take(MAX_LABEL_CHARS).collect()
    } else {
        cleaned.to_owned()
    }
}

fn sanitize_reason(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(160)
        .collect()
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut single = false;
    let mut double = false;
    let characters: Vec<(usize, char)> = line.char_indices().collect();
    for (index, character) in &characters {
        match character {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '#' if !single && !double => {
                let previous = line[..*index].chars().next_back();
                if previous.is_none_or(char::is_whitespace) || *index == 0 {
                    return &line[..*index];
                }
            }
            _ => {}
        }
    }
    line
}

fn split_yaml_pair(text: &str) -> Option<(&str, &str)> {
    let mut single = false;
    let mut double = false;
    for (index, character) in text.char_indices() {
        match character {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            ':' if !single && !double => {
                return Some((&text[..index], &text[index + 1..]));
            }
            _ => {}
        }
    }
    None
}

fn unquote_yaml_value(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        let inner = &value[1..value.len() - 1];
        let mut result = String::with_capacity(inner.len());
        let mut characters = inner.chars();
        while let Some(character) = characters.next() {
            if character != '\\' {
                result.push(character);
                continue;
            }
            match characters.next() {
                Some('n') => result.push('\n'),
                Some('r') => result.push('\r'),
                Some('t') => result.push('\t'),
                Some(other) => result.push(other),
                None => result.push('\\'),
            }
        }
        return result;
    }
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        return value[1..value.len() - 1].replace("''", "'");
    }
    value.to_owned()
}

/// Parse a small flow mapping `{name: x, type: ss, ...}`. Nested braces are
/// rejected by returning `None`; such an entry is reported as unsupported
/// rather than partially imported.
fn parse_flow_mapping(text: &str) -> Option<BTreeMap<String, String>> {
    let text = text.trim();
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    let mut mapping = BTreeMap::new();
    let mut current = String::new();
    let mut single = false;
    let mut double = false;
    let mut parts = Vec::new();
    for character in inner.chars() {
        match character {
            '\'' if !double => {
                single = !single;
                current.push(character);
            }
            '"' if !single => {
                double = !double;
                current.push(character);
            }
            '{' | '[' | '}' | ']' if !single && !double => return None,
            ',' if !single && !double => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(character),
        }
    }
    if single || double {
        return None;
    }
    parts.push(current);
    for part in parts {
        let (key, value) = split_yaml_pair(&part)?;
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        mapping.insert(key.to_ascii_lowercase(), unquote_yaml_value(value.trim()));
    }
    Some(mapping)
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

fn invalid(message: impl AsRef<str>) -> MeshError {
    MeshError::with_context(ErrorCode::InvalidConfiguration, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clash(nodes: &str) -> String {
        format!("port: 7890\nmode: rule\nproxies:\n{nodes}\nproxy-groups:\n  - name: auto\n")
    }

    #[test]
    fn parses_clash_yaml_and_reports_unsupported_protocols() {
        let input = clash(
            r#"  - name: "Home SS"
    type: ss
    server: 198.51.100.10
    port: 8388
    cipher: aes-256-gcm
    password: "p#ss word"
    udp: true
  - name: Phone
    type: socks5
    server: 198.51.100.11
    port: 1080
    username: static-user
    password: "proxy pass"
  - name: Work HTTP
    type: http
    server: 198.51.100.12
    port: 8080
  - name: VLESS
    type: vless
    server: 198.51.100.13
    port: 443
  - name: Plugin SS
    type: ss
    server: 198.51.100.14
    port: 8388
    cipher: aes-128-gcm
    password: x
    plugin: obfs
  - name: No Server
    type: socks5
    port: 1080"#,
        );
        let parsed = parse_subscription(&input).unwrap();
        assert_eq!(parsed.format, SubscriptionFormat::ClashYaml);
        assert_eq!(parsed.nodes.len(), 3);
        assert_eq!(parsed.nodes[0].label, "Home SS");
        assert_eq!(parsed.nodes[0].kind, SubscriptionNodeKind::Shadowsocks);
        assert_eq!(parsed.nodes[0].password(), Some("p#ss word"));
        assert_eq!(parsed.nodes[1].username.as_deref(), Some("static-user"));
        assert_eq!(parsed.nodes[1].password(), Some("proxy pass"));
        assert_eq!(parsed.nodes[2].kind, SubscriptionNodeKind::HttpConnect);
        assert_eq!(parsed.unsupported.len(), 3);
        let reasons = parsed
            .unsupported
            .iter()
            .map(|entry| entry.reason.as_str())
            .collect::<Vec<_>>();
        assert!(reasons.iter().any(|reason| reason.contains("vless")));
        assert!(reasons.iter().any(|reason| reason.contains("插件")));
        assert!(reasons.iter().any(|reason| reason.contains("server")));
        let debug = format!("{parsed:?}");
        assert!(!debug.contains("p#ss word"));
        assert!(!debug.contains("proxy pass"));
    }

    #[test]
    fn parses_base64_uri_subscriptions_and_plain_links() {
        let links = "socks5://static-user:proxy%20pass@198.51.100.20:1080#Phone\nss://YWVzLTI1Ni1nY206c2VjcmV0@198.51.100.21:8388#Home\nvmess://abc\n";
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(links);
        let parsed = parse_subscription(&encoded).unwrap();
        assert_eq!(parsed.format, SubscriptionFormat::Base64UriList);
        assert_eq!(parsed.nodes.len(), 2);
        assert_eq!(parsed.nodes[0].label, "Phone");
        assert_eq!(parsed.nodes[0].password(), Some("proxy pass"));
        assert_eq!(parsed.nodes[1].label, "Home");
        assert_eq!(parsed.unsupported.len(), 1);

        let plain = parse_subscription(links).unwrap();
        assert_eq!(plain.format, SubscriptionFormat::UriList);
        assert_eq!(plain.nodes.len(), 2);
    }

    #[test]
    fn parses_flow_style_clash_entries() {
        let input = clash(
            r#"  - {name: "Flow", type: socks5, server: 198.51.100.30, port: 1080, username: u, password: p}"#,
        );
        let parsed = parse_subscription(&input).unwrap();
        assert_eq!(parsed.nodes.len(), 1);
        assert_eq!(parsed.nodes[0].label, "Flow");
        assert_eq!(parsed.nodes[0].username.as_deref(), Some("u"));
    }

    #[test]
    fn duplicate_endpoints_are_unsupported_not_two_nodes() {
        let input = clash(
            r#"  - name: A
    type: socks5
    server: 198.51.100.40
    port: 1080
  - name: B
    type: socks5
    server: 198.51.100.40
    port: 1080"#,
        );
        let parsed = parse_subscription(&input).unwrap();
        assert_eq!(parsed.nodes.len(), 1);
        assert_eq!(parsed.unsupported.len(), 1);
    }

    #[test]
    fn comment_and_quoted_hash_are_handled() {
        let input = clash(
            r#"  - name: 'A #1' # inline comment
    type: socks5
    server: 198.51.100.50 # server
    port: 1080"#,
        );
        let parsed = parse_subscription(&input).unwrap();
        assert_eq!(parsed.nodes[0].label, "A #1");
        assert_eq!(parsed.nodes[0].endpoint.host, "198.51.100.50");
    }

    #[test]
    fn single_link_import_supports_auth_and_rejects_unsupported_protocols() {
        let node = parse_node_link("socks5://user:pass@198.51.100.60:1080#Node").unwrap();
        assert_eq!(node.kind, SubscriptionNodeKind::Socks5);
        assert_eq!(node.username.as_deref(), Some("user"));
        assert_eq!(node.password(), Some("pass"));
        let node = parse_node_link("http://198.51.100.61:8080").unwrap();
        assert_eq!(node.kind, SubscriptionNodeKind::HttpConnect);
        assert!(!node.has_credentials());
        assert!(parse_node_link("vmess://abc").is_err());
        assert!(
            parse_node_link("ss://YWVzLTI1Ni1nY206c2VjcmV0@198.51.100.62:8388?plugin=obfs#x")
                .is_err()
        );
    }

    #[test]
    fn invalid_subscriptions_are_typed_errors() {
        assert!(parse_subscription("").is_err());
        assert!(parse_subscription("not a subscription").is_err());
        assert!(parse_subscription("proxies: []").is_err());
    }

    #[test]
    fn node_limit_is_bounded() {
        let mut nodes = String::new();
        for index in 0..(MAX_SUBSCRIPTION_NODES + 5) {
            nodes.push_str(&format!(
                "  - name: n{index}\n    type: http\n    server: 198.51.100.70\n    port: {}\n",
                1000 + index
            ));
        }
        let parsed = parse_subscription(&clash(&nodes)).unwrap();
        assert_eq!(parsed.nodes.len(), MAX_SUBSCRIPTION_NODES);
        assert!(!parsed.unsupported.is_empty());
    }
}
