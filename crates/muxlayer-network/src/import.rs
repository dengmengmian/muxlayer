//! Unified import input resolution.
//!
//! Users paste or open one of many shapes: a subscription URL, a MuxLayer /
//! Clash / Shadowrocket / Nextin import link, a single node share link, a
//! multi-line URI list, Base64, a full Clash YAML, or an unsupported config
//! file. This module classifies the input without touching the network; the
//! service then routes subscription URLs through the subscription preview and
//! config payloads through the configuration import preview.

use serde::Serialize;

use crate::clash::{decode_base64_subscription, looks_like_clash_yaml};
use crate::error::{NetworkError, NetworkResult};

pub const MAX_IMPORT_INPUT_BYTES: usize = 3 * 1024 * 1024;

const NODE_SCHEMES: &[&str] = &[
    "ss",
    "ssr",
    "vmess",
    "vless",
    "trojan",
    "anytls",
    "hysteria",
    "hysteria2",
    "hy2",
    "tuic",
    "wireguard",
    "wg",
    "socks",
    "socks5",
    "http",
    "https",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedImport {
    Subscription {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    ConfigText {
        format: String,
        text: String,
    },
    /// Dynamic Outline access key resolved to the HTTPS URL that must be
    /// fetched. The URL is a credential: it is passed to the backend in
    /// memory and only persisted through the secret store.
    OutlineDynamic {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

impl ResolvedImport {
    pub fn format_label(&self) -> &str {
        match self {
            Self::Subscription { .. } => "subscription_url",
            Self::ConfigText { format, .. } => format.as_str(),
            Self::OutlineDynamic { .. } => "outline_dynamic",
        }
    }
}

fn single_line(text: &str) -> Option<&str> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    Some(first)
}

fn percent_decode_owned(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (
                (bytes[index + 1] as char).to_digit(16),
                (bytes[index + 2] as char).to_digit(16),
            ) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_query_param(value: &str) -> String {
    // url::form_urlencoded turns '+' into space; subscription query URLs may
    // contain '+' inside a token, so only percent decoding is applied here.
    let mut current = value.to_owned();
    for _ in 0..3 {
        let next = percent_decode_owned(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn validate_http_url(raw: &str) -> NetworkResult<String> {
    let candidate = raw.trim();
    if candidate.is_empty() || candidate.len() > crate::subscription::MAX_SUBSCRIPTION_URL {
        return Err(NetworkError::invalid("订阅 URL 长度无效"));
    }
    let parsed =
        url::Url::parse(candidate).map_err(|_| NetworkError::invalid("订阅 URL 格式无效"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(NetworkError::invalid("订阅 URL 仅支持 http/https"));
    }
    Ok(candidate.to_owned())
}

fn query_pairs(rest: &str) -> Vec<(String, String)> {
    let query = rest.split_once('?').map(|(_, query)| query).unwrap_or("");
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = decode_query_param(key);
            if key.is_empty() || key.len() > 64 {
                return None;
            }
            let value = decode_query_param(value);
            Some((key, value))
        })
        .collect()
}

/// Parse an import link. Returns `None` when the text is not a known import
/// link. Only `muxlayer://` and well-known cross-client install links are
/// recognised; node packages are never fetched or executed here.
fn parse_import_link(text: &str) -> NetworkResult<Option<ResolvedImport>> {
    if text.len() > 4096 {
        return Ok(None);
    }
    let Some((scheme, rest)) = text.split_once("://") else {
        return Ok(None);
    };
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        "muxlayer" | "nextin" | "clash" | "clash-verge" | "flclash" => {
            // muxlayer://install-config?url=... and third-party equivalents.
            let (head, params) = rest
                .split_once('?')
                .map(|(head, query)| (head, format!("?{query}")))
                .unwrap_or((rest, String::new()));
            let head = head.trim_matches('/').to_ascii_lowercase();
            if head != "install-config" && head != "install" && head != "add" {
                return Ok(None);
            }
            if !params.is_empty() {
                let mut link_url: Option<String> = None;
                let mut link_name: Option<String> = None;
                for (key, value) in query_pairs(&params) {
                    if key == "url" && !value.trim().is_empty() && link_url.is_none() {
                        link_url = Some(validate_http_url(&value)?);
                    } else if key == "name" && link_name.is_none() {
                        link_name = link_display_name(&value);
                    }
                }
                if let Some(url) = link_url {
                    return Ok(Some(ResolvedImport::Subscription {
                        url,
                        name: link_name,
                    }));
                }
            }
            Err(NetworkError::invalid(
                "导入链接缺少 url 参数（需要 http/https 订阅地址）",
            ))
        }
        "sing-box" => {
            let head = rest.split(['?', '/']).next().unwrap_or("");
            if head.eq_ignore_ascii_case("import-remote-profile") {
                let mut link_url: Option<String> = None;
                let mut link_name: Option<String> = None;
                for (key, value) in query_pairs(rest) {
                    if key == "url" && !value.trim().is_empty() && link_url.is_none() {
                        link_url = Some(validate_http_url(&value)?);
                    } else if key == "name" && link_name.is_none() {
                        link_name = link_display_name(&value);
                    }
                }
                if let Some(url) = link_url {
                    return Ok(Some(ResolvedImport::Subscription {
                        url,
                        name: link_name,
                    }));
                }
                return Err(NetworkError::invalid("导入链接缺少 url 参数"));
            }
            Ok(None)
        }
        "shadowrocket" => {
            let Some(payload) = rest
                .strip_prefix("add/")
                .or_else(|| rest.strip_prefix("install/"))
                .or_else(|| rest.strip_prefix("add?").map(|_| ""))
            else {
                return Ok(None);
            };
            if rest.starts_with("add?") {
                for (key, value) in query_pairs(rest) {
                    if key == "url" && !value.trim().is_empty() {
                        if let Some(resolved) = resolve_sub_or_node(&value) {
                            return Ok(Some(resolved));
                        }
                    }
                }
                return Ok(None);
            }
            let decoded = percent_decode_owned(payload);
            if let Some(resolved) = resolve_sub_or_node(&decoded) {
                return Ok(Some(resolved));
            }
            if let Some(decoded_base64) = decode_base64_subscription(&decoded) {
                if let Some(resolved) = resolve_sub_or_node(decoded_base64.trim()) {
                    return Ok(Some(resolved));
                }
            }
            // A shadowrocket://add/... link carrying a raw node package is
            // treated as config text so the normal preview reports issues.
            Ok(Some(ResolvedImport::ConfigText {
                format: "uri-list".to_owned(),
                text: decoded,
            }))
        }
        _ => Ok(None),
    }
}

/// Optional display name carried by an import deep link. Control characters
/// are stripped, surrounding whitespace is trimmed and the length is bounded.
fn link_display_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(80)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn resolve_sub_or_node(value: &str) -> Option<ResolvedImport> {
    let trimmed = value.trim();
    if let Some(encoded) = trimmed.strip_prefix("sub://") {
        if let Some(decoded) = decode_base64_subscription(encoded) {
            return resolve_sub_or_node(decoded.trim());
        }
    }
    if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && validate_http_url(trimmed).is_ok()
    {
        return Some(ResolvedImport::Subscription {
            url: trimmed.to_owned(),
            name: None,
        });
    }
    if let Some((scheme, _)) = trimmed.split_once("://") {
        if NODE_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
            return Some(ResolvedImport::ConfigText {
                format: "uri-list".to_owned(),
                text: trimmed.to_owned(),
            });
        }
    }
    None
}

fn classify_config_text(text: &str) -> NetworkResult<ResolvedImport> {
    if looks_like_clash_yaml(text) {
        return Ok(ResolvedImport::ConfigText {
            format: "clash_yaml".to_owned(),
            text: text.to_owned(),
        });
    }
    let trimmed = text.trim();
    if crate::outline::looks_like_outline_config(trimmed) {
        crate::outline::analyze_payload(trimmed)?;
        return Ok(ResolvedImport::ConfigText {
            format: "outline_config".to_owned(),
            text: trimmed.to_owned(),
        });
    }
    let has_surge_sections = trimmed.starts_with("[")
        && trimmed.contains("[Proxy]")
        && (trimmed.contains("[Proxy Group]") || trimmed.contains("[Rule]"));
    if has_surge_sections {
        return Err(NetworkError::invalid(
            "检测到 Surge 配置：当前尚未支持 Surge 完整配置转换，请使用订阅链接或 Clash 配置",
        ));
    }
    if trimmed.contains("[General]") && trimmed.contains("[Proxy]") && !trimmed.contains("://") {
        return Err(NetworkError::invalid(
            "检测到 Shadowrocket 配置文件：当前仅支持其中的节点订阅/节点分享链接导入，尚未支持规则与模块迁移",
        ));
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(value)
                if value
                    .get("outbounds")
                    .and_then(|outbounds| outbounds.as_array())
                    .is_some_and(|outbounds| {
                        outbounds.iter().any(|outbound| {
                            outbound.get("type").is_some_and(|kind| kind.is_string())
                        })
                    }) =>
            {
                Err(NetworkError::invalid(
                    "检测到 sing-box JSON 配置：当前仅支持导入其中的节点订阅，尚未支持 sing-box 完整配置转换",
                ))
            }
            Ok(_) => Err(NetworkError::invalid(
                "JSON 内容不是可识别的订阅配置（仅支持 Clash YAML / 节点订阅）",
            )),
            Err(_) => Err(NetworkError::invalid("JSON 解析失败，请检查格式")),
        };
    }
    if let Some(decoded) = decode_base64_subscription(trimmed) {
        let decoded = decoded.trim().to_owned();
        if looks_like_clash_yaml(&decoded) {
            return Ok(ResolvedImport::ConfigText {
                format: "clash_yaml".to_owned(),
                text: decoded,
            });
        }
        return Ok(ResolvedImport::ConfigText {
            format: "base64_uri_list".to_owned(),
            text: decoded,
        });
    }
    if trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .any(|line| {
            line.split_once("://").is_some_and(|(scheme, _)| {
                NODE_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str())
            })
        })
    {
        return Ok(ResolvedImport::ConfigText {
            format: "uri_list".to_owned(),
            text: trimmed.to_owned(),
        });
    }
    Err(NetworkError::invalid(
        "无法识别输入格式：请粘贴订阅 URL、节点链接或 Clash YAML，也可导入文件/二维码",
    ))
}

/// Resolve any user-provided import input into a subscription URL or config
/// text. Does not perform network I/O, persistence or runtime changes.
pub fn resolve_import_input(raw: &str) -> NetworkResult<ResolvedImport> {
    let text = raw.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(NetworkError::invalid("导入内容为空"));
    }
    if text.len() > MAX_IMPORT_INPUT_BYTES {
        return Err(NetworkError::invalid("导入内容超过 3MiB 上限"));
    }
    if let Some(line) = single_line(text) {
        if line.contains("://") {
            let scheme = line
                .split_once("://")
                .map(|(scheme, _)| scheme.to_ascii_lowercase())
                .unwrap_or_default();
            if scheme == "http" || scheme == "https" {
                return Ok(ResolvedImport::Subscription {
                    url: validate_http_url(line)?,
                    name: None,
                });
            }
            if scheme == "ssconf" {
                let source = crate::outline::resolve_dynamic_url(line)?;
                return Ok(ResolvedImport::OutlineDynamic {
                    url: source.fetch_url,
                    name: source.name,
                });
            }
            if let Some(resolved) = parse_import_link(line)? {
                return Ok(resolved);
            }
            if NODE_SCHEMES.contains(&scheme.as_str()) {
                return Ok(ResolvedImport::ConfigText {
                    format: "uri-list".to_owned(),
                    text: line.to_owned(),
                });
            }
            return Err(NetworkError::invalid(format!(
                "不支持的链接协议 {scheme}：请粘贴订阅 URL、受支持的节点链接或 Clash 配置"
            )));
        }
    }
    classify_config_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_plain_subscription_urls() {
        let resolved = resolve_import_input("https://example.com/sub?token=abc").unwrap();
        assert_eq!(
            resolved,
            ResolvedImport::Subscription {
                url: "https://example.com/sub?token=abc".to_owned(),
                name: None,
            }
        );
        assert!(resolve_import_input("ftp://example.com/sub").is_err());
        assert!(resolve_import_input("not a url").is_err());
        assert!(resolve_import_input("   ").is_err());
    }

    #[test]
    fn resolves_muxlayer_deeplink_with_encoding_and_chinese_name() {
        let decoded = resolve_import_input(
            "muxlayer://install-config?url=https%3A%2F%2Fexample.com%2Fsub%3Ftoken%3Da%252Bb&name=%E6%B5%8B%E8%AF%95",
        )
        .unwrap();
        assert_eq!(
            decoded,
            ResolvedImport::Subscription {
                url: "https://example.com/sub?token=a+b".to_owned(),
                name: Some("测试".to_owned()),
            }
        );
        let name_before_url = resolve_import_input(
            "muxlayer://install-config?name=My%20Sub&url=https%3A%2F%2Fexample.com%2Fsub",
        )
        .unwrap();
        assert_eq!(
            name_before_url,
            ResolvedImport::Subscription {
                url: "https://example.com/sub".to_owned(),
                name: Some("My Sub".to_owned()),
            }
        );
        let double = resolve_import_input(
            "muxlayer://install-config?url=https%253A%252F%252Fexample.com%252Fsub",
        )
        .unwrap();
        assert_eq!(
            double,
            ResolvedImport::Subscription {
                url: "https://example.com/sub".to_owned(),
                name: None,
            }
        );
    }

    #[test]
    fn resolves_clash_nextin_and_shadowrocket_links() {
        for link in [
            "clash://install-config?url=https%3A%2F%2Fexample.com%2Fclash",
            "nextin://install-config?url=https%3A%2F%2Fexample.com%2Fnextin",
            "shadowrocket://add/https%3A%2F%2Fexample.com%2Frocket",
            "shadowrocket://add/sub://aHR0cHM6Ly9leGFtcGxlLmNvbS9zdWI=",
            "sing-box://import-remote-profile?url=https%3A%2F%2Fexample.com%2Fsing",
        ] {
            match resolve_import_input(link).unwrap() {
                ResolvedImport::Subscription { url, .. } => {
                    assert!(url.starts_with("https://example.com/"), "{link} -> {url}");
                }
                other => panic!("{link} resolved to {other:?}"),
            }
        }
        assert!(resolve_import_input("muxlayer://install-config?url=file:///etc/passwd").is_err());
        assert!(resolve_import_input("muxlayer://install-config").is_err());
    }

    #[test]
    fn resolves_node_lines_base64_and_yaml() {
        let single = "anytls://secret@node.example.com:443?sni=a.example.com#Node";
        match resolve_import_input(single).unwrap() {
            ResolvedImport::ConfigText { format, .. } => assert_eq!(format, "uri-list"),
            other => panic!("unexpected {other:?}"),
        }
        let base64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            "ss://YWVzLTEyOC1nY206cGFzcw==@1.2.3.4:443#A\nanytls://pw@h.example.com:443#B\n",
        );
        match resolve_import_input(&base64).unwrap() {
            ResolvedImport::ConfigText { format, text } => {
                assert_eq!(format, "base64_uri_list");
                assert!(text.contains("anytls://"));
            }
            other => panic!("unexpected {other:?}"),
        }
        let yaml = "proxies:\n  - name: a\n    type: anytls\n";
        match resolve_import_input(yaml).unwrap() {
            ResolvedImport::ConfigText { format, .. } => assert_eq!(format, "clash_yaml"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            resolve_import_input("{\"outbounds\":[{\"type\":\"anytls\"}]}")
                .unwrap_err()
                .message
                .contains("sing-box")
        );
        assert!(
            resolve_import_input("[Proxy]\na = b\n[Proxy Group]\nx = select\n")
                .unwrap_err()
                .message
                .contains("Surge")
        );
        assert!(resolve_import_input("hello world").is_err());
    }
    #[test]
    fn resolves_outline_dynamic_keys_and_configs() {
        match resolve_import_input("ssconf://keys.example.com/a1b2c3#My%20Outline").unwrap() {
            ResolvedImport::OutlineDynamic { url, name } => {
                assert_eq!(url, "https://keys.example.com/a1b2c3");
                assert_eq!(name.as_deref(), Some("My Outline"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(resolve_import_input("ssconf:///only-path").is_err());
        assert!(resolve_import_input("ssconf://keys.example.com/path#%0Aname").is_err());

        let json =
            r#"{"server":"h.example","server_port":8388,"password":"pw","method":"aes-128-gcm"}"#;
        match resolve_import_input(json).unwrap() {
            ResolvedImport::ConfigText { format, .. } => assert_eq!(format, "outline_config"),
            other => panic!("unexpected {other:?}"),
        }
        let yaml = "transport:\n  $type: tcpudp\n  tcp:\n    $type: shadowsocks\n    endpoint: h.example:8388\n    cipher: aes-128-gcm\n    secret: pw\n";
        match resolve_import_input(yaml).unwrap() {
            ResolvedImport::ConfigText { format, .. } => assert_eq!(format, "outline_config"),
            other => panic!("unexpected {other:?}"),
        }
        let unsupported = "transport:\n  $type: tcpudp\n  tcp:\n    $type: shadowsocks\n    endpoint:\n      $type: websocket\n      url: wss://h.example/x\n    cipher: aes-128-gcm\n    secret: pw\n";
        let error = resolve_import_input(unsupported).unwrap_err();
        assert!(error.message.contains("websocket"), "{error:?}");
        let service_error =
            resolve_import_input(r#"{"error":{"message":"Quota exceeded"}}"#).unwrap_err();
        assert!(service_error.message.contains("Quota exceeded"));
    }
}
