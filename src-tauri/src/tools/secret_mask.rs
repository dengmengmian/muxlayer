//! 配置值脱敏,以及识别「前端把脱敏值原样传回来」的占位符。
//!
//! 所有返回给界面的配置值都先过这里;写回文件前再用 [`is_placeholder`] 拦一道,
//! 保证掩码字符永远不会落进用户的配置文件。

pub const MASK: &str = "••••••••";

const SENSITIVE_MARKERS: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "AUTH",
    "CREDENTIAL",
    "COOKIE",
];
/// 名字里带 KEY / TOKEN,但值只是环境变量名,不是密钥。
const ENV_NAME_SUFFIXES: &[&str] = &["ENV", "ENV_VAR"];

/// 键名是否表示密钥。只看名字最后一段,调用方传叶子键。
pub fn is_sensitive_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase().replace('-', "_");
    if ENV_NAME_SUFFIXES.iter().any(|s| upper.ends_with(s)) {
        return false;
    }
    upper.ends_with("_PAT") || SENSITIVE_MARKERS.iter().any(|m| upper.contains(m))
}

/// 值本身看起来像密钥(键名不敏感时的兜底):已知前缀,或一整段无分隔的长随机串。
pub fn looks_secret(value: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "ag_local_",
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "AIza",
        "AKIA",
        "eyJ",
    ];
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("bearer ") || lower.starts_with("basic ") {
        return true;
    }
    // 数据库连接串之类。
    if lower.contains("password=") || lower.contains("pwd=") {
        return true;
    }
    if PREFIXES.iter().any(|p| value.starts_with(p)) {
        return true;
    }
    value.len() >= 24
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && value.bytes().any(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b.is_ascii_alphabetic())
}

/// 固定长度掩码;够长的值保留末 4 位,便于人眼区分两个不同的密钥。
pub fn mask(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = value.chars().collect();
    let suffix: String = if chars.len() >= 12 {
        chars[chars.len() - 4..].iter().collect()
    } else {
        String::new()
    };
    let prefix = if value.starts_with("ag_local_") {
        "ag_local_"
    } else {
        ""
    };
    format!("{prefix}{MASK}{suffix}")
}

/// 展示一个键值:敏感的整体掩码,URL 只掩掉账号密码与敏感查询参数。
pub fn display(key: &str, value: &str) -> String {
    if is_sensitive_key(key) || looks_secret(value) {
        mask(value)
    } else if value.contains("://") {
        mask_url(value)
    } else {
        value.to_string()
    }
}

/// 掩掉 URL 里的 `user:pass@` 和敏感查询参数;其余部分逐字保留。
pub fn mask_url(raw: &str) -> String {
    let Some(scheme_end) = raw.find("://").map(|i| i + 3) else {
        return raw.to_string();
    };
    let (head, rest) = raw.split_at(scheme_end);
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let authority = match authority.rfind('@') {
        Some(at) => format!("{MASK}{}", &authority[at..]),
        None => authority.to_string(),
    };
    let (path, query) = match tail.find('?') {
        Some(q) => (&tail[..q], Some(&tail[q + 1..])),
        None => (tail, None),
    };
    let mut out = format!("{head}{authority}{path}");
    if let Some(query) = query {
        let (query, fragment) = match query.find('#') {
            Some(h) => (&query[..h], &query[h..]),
            None => (query, ""),
        };
        let parts: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, v)) if is_sensitive_key(k) || looks_secret(v) => {
                    format!("{k}={}", mask(v))
                }
                _ => pair.to_string(),
            })
            .collect();
        out.push('?');
        out.push_str(&parts.join("&"));
        out.push_str(fragment);
    }
    out
}

/// 掩掉命令行参数里的密钥:`--api-key xxx`、`--token=xxx`、`KEY=xxx`、带凭据的 URL。
pub fn mask_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut previous_flag_is_secret = false;
    for arg in args {
        let is_flag = arg.starts_with('-');
        if previous_flag_is_secret && !is_flag {
            out.push(mask(arg));
            previous_flag_is_secret = false;
            continue;
        }
        previous_flag_is_secret = false;
        match arg.split_once('=') {
            Some((name, value)) if !name.contains("://") => {
                out.push(format!(
                    "{name}={}",
                    display(name.trim_start_matches('-'), value)
                ));
            }
            _ => {
                previous_flag_is_secret = is_flag && is_sensitive_key(arg.trim_start_matches('-'));
                out.push(display("", arg));
            }
        }
    }
    out
}

/// 值里是否含掩码字符(我们自己的 `••••`,或旧界面用的星号)。
pub fn is_placeholder(value: &str) -> bool {
    value.contains("••")
        || value.contains("****")
        || (value.chars().count() >= 3 && value.chars().all(|c| c == '*'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_keys_exclude_env_var_names() {
        assert!(is_sensitive_key("GITHUB_TOKEN"));
        assert!(is_sensitive_key("x-api-key"));
        assert!(is_sensitive_key("GH_PAT"));
        assert!(!is_sensitive_key("PATH_HINT"));
        assert!(!is_sensitive_key("bearer_token_env_var"));
        assert!(!is_sensitive_key("apiKeyEnv"));
    }

    #[test]
    fn mask_never_contains_the_secret_and_is_recognised_as_placeholder() {
        for secret in [
            "short",
            "ag_local_abcdefghijklmnop",
            "密钥密钥密钥密钥密钥密钥",
            "sk-é",
        ] {
            let masked = mask(secret);
            assert!(!masked.contains(secret));
            assert!(is_placeholder(&masked), "{masked}");
        }
        assert_eq!(mask(""), "");
        assert!(!is_placeholder("plain-value"));
        assert!(!is_placeholder("*"));
    }

    #[test]
    fn urls_keep_everything_but_credentials() {
        assert_eq!(
            mask_url("https://u:p@h.example:8443/mcp?team=a&api_key=abc#x"),
            format!("https://{MASK}@h.example:8443/mcp?team=a&api_key={MASK}#x")
        );
        assert_eq!(
            mask_url("http://127.0.0.1:9090/v1"),
            "http://127.0.0.1:9090/v1"
        );
    }

    #[test]
    fn args_mask_flag_values_and_assignments() {
        let args: Vec<String> = [
            "-y",
            "pkg",
            "--api-key",
            "abc",
            "--token=def",
            "--port",
            "1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            mask_args(&args),
            vec![
                "-y".to_string(),
                "pkg".into(),
                "--api-key".into(),
                MASK.into(),
                format!("--token={MASK}"),
                "--port".into(),
                "1".into()
            ]
        );
    }
}
