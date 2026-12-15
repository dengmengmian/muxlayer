//! 从磁盘上读出「这个客户端现在会把请求发到哪、带什么令牌」。
//!
//! 每个客户端模块实现自己的 `read_connection()`,返回同一种结构;是否仍指向当前
//! 网关由 `client_status` 统一判断,不再各自靠令牌前缀猜。

use std::path::Path;

use serde::Serialize;

use crate::errors::AppError;
use crate::storage::apply_history::ClientSnapshot;
use crate::tools::config_plan::PlannedFile;

/// 接入要写进客户端的网关信息。
#[derive(Debug, Clone)]
pub struct GatewayTarget {
    pub host: String,
    pub port: i64,
    pub token: String,
}

impl GatewayTarget {
    pub fn new(host: &str, port: i64, token: &str) -> Self {
        Self {
            host: host.to_string(),
            port,
            token: token.to_string(),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}:{}{path}", self.host, self.port)
    }
}

/// 配置里的一个值,以及它在哪个文件的哪个键。
#[derive(Debug, Clone, Default)]
pub struct ConfigValue {
    pub file: String,
    pub key: String,
    pub value: Option<String>,
}

impl ConfigValue {
    pub fn new(file: &str, key: impl Into<String>, value: Option<String>) -> Self {
        Self {
            file: file.to_string(),
            key: key.into(),
            value: value.filter(|v| !v.trim().is_empty()),
        }
    }
}

/// 客户端是否选用了这套配置(例如 Codex 的 `model_provider`)。
#[derive(Debug, Clone)]
pub struct Selection {
    pub current: ConfigValue,
    pub expected: String,
    pub is_selected: bool,
}

#[derive(Debug, Clone)]
pub struct ConnectionOnDisk {
    /// 配置段名字本身就属于 MuxLayer(如 `providers.muxlayer`);false 表示和用户共用
    /// 的位置(如 Claude Code 的 env),要靠令牌或地址判断是不是我们写的。
    pub is_dedicated_slot: bool,
    pub base_url: ConfigValue,
    /// 正确地址的路径部分:`/v1` 或空。
    pub url_path: &'static str,
    pub token: ConfigValue,
    pub selection: Option<Selection>,
    /// 配置里写明的模型。
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReadFailureReason {
    PermissionDenied,
    NotUtf8,
    InvalidSyntax,
    /// 家目录不可用等导致路径都定不下来。
    PathUnavailable,
    Io,
}

/// 配置存在但读不出来。`message` 不含文件内容。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ConfigReadFailure {
    pub path: String,
    pub reason: ReadFailureReason,
    pub message: String,
}

impl ConfigReadFailure {
    pub fn invalid(path: &Path, message: impl std::fmt::Display) -> Self {
        Self {
            path: path.display().to_string(),
            reason: ReadFailureReason::InvalidSyntax,
            message: message.to_string(),
        }
    }

    pub fn from_io(path: &Path, error: &std::io::Error) -> Self {
        let reason = match error.kind() {
            std::io::ErrorKind::PermissionDenied => ReadFailureReason::PermissionDenied,
            std::io::ErrorKind::InvalidData => ReadFailureReason::NotUtf8,
            _ => ReadFailureReason::Io,
        };
        Self {
            path: path.display().to_string(),
            reason,
            message: error.to_string(),
        }
    }
}

impl From<AppError> for ConfigReadFailure {
    fn from(error: AppError) -> Self {
        Self {
            path: String::new(),
            reason: ReadFailureReason::PathUnavailable,
            message: error.message,
        }
    }
}

/// 不存在 → `None`。
pub fn read_text(path: &Path) -> Result<Option<String>, ConfigReadFailure> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ConfigReadFailure::from_io(path, &e)),
    }
}

/// 读 TOML / YAML / JSON 并统一成 JSON 值,便于按路径取字段;不存在或空文件 → `None`。
pub fn read_document(path: &Path) -> Result<Option<serde_json::Value>, ConfigReadFailure> {
    let Some(text) = read_text(path)?.filter(|t| !t.trim().is_empty()) else {
        return Ok(None);
    };
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let value = match extension.as_str() {
        "toml" => {
            // 只取 message():TomlError 的完整输出会带上出错那一行原文,可能含密钥。
            let doc = text
                .parse::<toml_edit::DocumentMut>()
                .map_err(|e| ConfigReadFailure::invalid(path, e.message()))?;
            crate::tools::config_diff::toml_to_json(doc.as_item())
        }
        "yaml" | "yml" => serde_yaml::from_str(&text)
            .map_err(|e| ConfigReadFailure::invalid(path, yaml_error(&e)))?,
        _ => serde_json::from_str(&text).map_err(|e| ConfigReadFailure::invalid(path, e))?,
    };
    match value {
        serde_json::Value::Object(_) => Ok(Some(value)),
        // 只有注释的 YAML。
        serde_json::Value::Null => Ok(None),
        _ => Err(ConfigReadFailure::invalid(
            path,
            "the top level is not a set of keys",
        )),
    }
}

fn yaml_error(error: &serde_yaml::Error) -> String {
    match error.location() {
        Some(at) => format!("invalid YAML at line {} column {}", at.line(), at.column()),
        None => "invalid YAML".to_string(),
    }
}

/// `doc[a][b][c]` 的字符串值。用路径段而不是 JSON pointer:键名里可能有 `/`。
pub fn string_at(doc: Option<&serde_json::Value>, path: &[&str]) -> Option<String> {
    path.iter()
        .try_fold(doc?, |value, key| value.get(*key))?
        .as_str()
        .map(String::from)
}

pub fn has_path(doc: Option<&serde_json::Value>, path: &[&str]) -> bool {
    doc.and_then(|doc| path.iter().try_fold(doc, |value, key| value.get(*key)))
        .is_some()
}

/// 接入前的官方配置:优先用接入时存的备份,没有(旧版本接入的客户端没存)就用历史快照。
pub fn official_source(
    saved: &Path,
    fallback: Option<&ClientSnapshot>,
    name: &str,
    code: &'static str,
) -> Result<Option<String>, AppError> {
    if let Some(text) = crate::tools::client_files::read_optional(saved, code)? {
        return Ok(Some(text));
    }
    Ok(fallback
        .and_then(|snapshot| snapshot.files.iter().find(|file| file.name == name))
        .filter(|file| file.existed && !file.content_omitted)
        .map(|file| file.content.clone()))
}

/// 把接入前的内容存进 MuxLayer 数据目录(0600)。原文件不存在时删除旧备份,避免以后
/// 恢复出很久以前的值。
pub fn own_backup(
    saved: &Path,
    original: Option<&str>,
    code: &'static str,
) -> Result<PlannedFile, AppError> {
    Ok(PlannedFile::new(
        "official backup",
        saved.to_path_buf(),
        crate::tools::client_files::read_optional(saved, code)?,
        original.map(String::from),
        Some(crate::tools::client_files::SECRET_FILE_MODE),
    ))
}

/// 现有 TOML 必须能解析才允许改写;按文本行合并的写法在坏文件上会写出更坏的文件。
pub fn require_toml(content: &str, path: &Path, code: &'static str) -> Result<(), AppError> {
    content
        .parse::<toml_edit::DocumentMut>()
        .map(|_| ())
        .map_err(|e| {
            AppError::new(
                code,
                format!("{} is not valid TOML: {}", path.display(), e.message()),
            )
        })
}

/// 「选用 MuxLayer」的那个键:顶层键,或某个段里的键。
pub enum TomlSelector {
    Top(&'static str),
    InSection(&'static str, &'static str),
}

impl TomlSelector {
    fn raw_value(&self, content: &str) -> Option<String> {
        use crate::tools::toml_merge;
        match self {
            Self::Top(key) => toml_merge::top_level_raw_value(content, key),
            Self::InSection(section, key) => {
                toml_merge::top_level_raw_value(&toml_merge::section_body(content, section)?, key)
            }
        }
    }
}

/// 切回官方的通用实现(Kimi / Grok / CodeLeveler):选择键仍是我们写的值时写回原值
/// (没有原值就删掉),并删除我们自己的段;其它内容逐字节保留。
pub fn restore_toml(
    current: &str,
    official: Option<&str>,
    selector: &TomlSelector,
    owned_values: &[&str],
    owned_sections: &[String],
) -> Result<String, toml_edit::TomlError> {
    use crate::tools::toml_merge;
    let is_owned = |raw: &str| owned_values.contains(&raw.trim().trim_matches('"'));
    let mut out = current.to_string();
    if selector.raw_value(&out).as_deref().is_some_and(is_owned) {
        let original = official
            .and_then(|text| selector.raw_value(text))
            .filter(|raw| !is_owned(raw));
        out = match (selector, original) {
            (TomlSelector::Top(key), Some(raw)) => {
                toml_merge::upsert_top_level_key(&out, key, &raw)
            }
            (TomlSelector::Top(key), None) => toml_merge::remove_top_level_key(&out, key),
            (TomlSelector::InSection(section, key), Some(raw)) => {
                toml_merge::upsert_section_key(&out, section, key, &raw)
            }
            (TomlSelector::InSection(section, key), None) => {
                let mut doc = out.parse::<toml_edit::DocumentMut>()?;
                if let Some(table) = doc.get_mut(section).and_then(|t| t.as_table_like_mut()) {
                    table.remove(key);
                    if table.is_empty() {
                        doc.remove(section);
                    }
                }
                doc.to_string()
            }
        };
    }
    for section in owned_sections {
        out = toml_merge::remove_section(&out, section);
    }
    Ok(out)
}
