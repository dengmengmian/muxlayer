//! 配置文件的「键级差异」:把两份文本解析成扁平的 键 → 值,列出增 / 删 / 改。
//! 所有值都已脱敏,可以直接给界面展示。

use std::collections::BTreeMap;

use serde::Serialize;

use crate::tools::secret_mask;

/// 单个值最多展示这么多字符。
const MAX_VALUE_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFormat {
    Toml,
    Json,
    Yaml,
    Env,
    Text,
}

impl ConfigFormat {
    pub fn from_file_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".toml") {
            Self::Toml
        } else if lower.ends_with(".json") || lower == "profile" || lower == "meta" {
            // Claude Desktop 的历史快照用 profile / meta 作文件名,内容是 JSON。
            Self::Json
        } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
            Self::Yaml
        } else if lower.ends_with(".env") {
            Self::Env
        } else {
            Self::Text
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyChangeKind {
    Added,
    Removed,
    Changed,
}

/// 一个键的前后值(已脱敏)。
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct KeyChange {
    pub key: String,
    pub kind: KeyChangeKind,
    pub before: Option<String>,
    pub after: Option<String>,
    /// 值是密钥,before / after 是掩码。
    pub is_secret: bool,
}

struct Leaf {
    raw: String,
    shown: String,
    is_secret: bool,
}

/// 解析失败返回 `None`(纯文本也是),界面按「整个文件变化」展示。
pub fn key_changes(
    format: ConfigFormat,
    before: Option<&str>,
    after: Option<&str>,
) -> Option<Vec<KeyChange>> {
    let before = flatten(format, before.unwrap_or_default())?;
    let after = flatten(format, after.unwrap_or_default())?;
    let mut out = Vec::new();
    for (key, old) in &before {
        match after.get(key) {
            None => out.push(KeyChange {
                key: key.clone(),
                kind: KeyChangeKind::Removed,
                before: Some(old.shown.clone()),
                after: None,
                is_secret: old.is_secret,
            }),
            Some(new) if new.raw != old.raw => out.push(KeyChange {
                key: key.clone(),
                kind: KeyChangeKind::Changed,
                before: Some(old.shown.clone()),
                after: Some(new.shown.clone()),
                is_secret: old.is_secret || new.is_secret,
            }),
            Some(_) => {}
        }
    }
    for (key, new) in &after {
        if !before.contains_key(key) {
            out.push(KeyChange {
                key: key.clone(),
                kind: KeyChangeKind::Added,
                before: None,
                after: Some(new.shown.clone()),
                is_secret: new.is_secret,
            });
        }
    }
    Some(out)
}

fn flatten(format: ConfigFormat, content: &str) -> Option<BTreeMap<String, Leaf>> {
    let mut out = BTreeMap::new();
    if content.trim().is_empty() {
        return (format != ConfigFormat::Text).then_some(out);
    }
    match format {
        ConfigFormat::Text => return None,
        ConfigFormat::Json => walk("", "", &serde_json::from_str(content).ok()?, &mut out),
        ConfigFormat::Yaml => walk("", "", &serde_yaml::from_str(content).ok()?, &mut out),
        ConfigFormat::Toml => {
            let doc = content.parse::<toml_edit::DocumentMut>().ok()?;
            walk("", "", &table_to_json(doc.as_table()), &mut out);
        }
        ConfigFormat::Env => {
            for line in content.lines() {
                let line = line.trim();
                let line = line.strip_prefix("export ").unwrap_or(line);
                if line.starts_with('#') {
                    continue;
                }
                if let Some((key, value)) = line.split_once('=') {
                    let key = key.trim();
                    out.insert(key.to_string(), leaf(key, value.trim()));
                }
            }
        }
    }
    // 整份是空的({} 或 null)时只有一个没有名字的键,那不是一项配置。
    out.remove("");
    Some(out)
}

fn leaf(key: &str, value: &str) -> Leaf {
    let shown = secret_mask::display(key, value);
    let is_secret = shown != value;
    Leaf {
        raw: value.to_string(),
        shown: shown.chars().take(MAX_VALUE_CHARS).collect(),
        is_secret,
    }
}

fn walk(path: &str, leaf_key: &str, value: &serde_json::Value, out: &mut BTreeMap<String, Leaf>) {
    use serde_json::Value;
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, child) in map {
                let segment = if key.contains('.') {
                    format!("\"{key}\"")
                } else {
                    key.clone()
                };
                let child_path = if path.is_empty() {
                    segment
                } else {
                    format!("{path}.{segment}")
                };
                walk(&child_path, key, child, out);
            }
        }
        Value::Array(items) if items.iter().any(|i| i.is_object() || i.is_array()) => {
            for (index, child) in items.iter().enumerate() {
                walk(&format!("{path}[{index}]"), leaf_key, child, out);
            }
        }
        Value::Array(items) if items.iter().all(Value::is_string) => {
            let raw: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            let masked = secret_mask::mask_args(&raw);
            let text = |v: &[String]| serde_json::to_string(v).unwrap_or_default();
            out.insert(
                path.to_string(),
                Leaf {
                    raw: text(&raw),
                    shown: text(&masked).chars().take(MAX_VALUE_CHARS).collect(),
                    is_secret: raw != masked,
                },
            );
        }
        Value::String(text) => {
            let mut entry = leaf(leaf_key, text);
            // 带引号,和数字 / 布尔的同形文本区分开:"1" 改成 1 也是变化。
            entry.raw = value.to_string();
            out.insert(path.to_string(), entry);
        }
        other => {
            let text = other.to_string();
            out.insert(
                path.to_string(),
                Leaf {
                    shown: text.chars().take(MAX_VALUE_CHARS).collect(),
                    raw: text,
                    is_secret: false,
                },
            );
        }
    }
}

/// toml_edit 节点 → JSON,只用于展示与比较。日期等无对应类型的值按原文字符串。
pub fn toml_to_json(item: &toml_edit::Item) -> serde_json::Value {
    match item {
        toml_edit::Item::None => serde_json::Value::Null,
        toml_edit::Item::Value(value) => toml_value_to_json(value),
        toml_edit::Item::Table(table) => table_to_json(table),
        toml_edit::Item::ArrayOfTables(tables) => {
            serde_json::Value::Array(tables.iter().map(table_to_json).collect())
        }
    }
}

fn table_to_json(table: &toml_edit::Table) -> serde_json::Value {
    serde_json::Value::Object(
        table
            .iter()
            .map(|(key, item)| (key.to_string(), toml_to_json(item)))
            .collect(),
    )
}

fn toml_value_to_json(value: &toml_edit::Value) -> serde_json::Value {
    use toml_edit::Value;
    match value {
        Value::String(s) => s.value().clone().into(),
        Value::Integer(i) => (*i.value()).into(),
        Value::Float(f) => serde_json::json!(*f.value()),
        Value::Boolean(b) => (*b.value()).into(),
        Value::Datetime(d) => d.value().to_string().into(),
        Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(toml_value_to_json).collect())
        }
        Value::InlineTable(table) => serde_json::Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.to_string(), toml_value_to_json(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_root_is_not_a_change() {
        for empty in ["null", "{}"] {
            let changes = key_changes(
                ConfigFormat::Json,
                Some(empty),
                Some(r#"{"docs":{"command":"npx"}}"#),
            );
            let keys: Vec<_> = changes.unwrap().into_iter().map(|c| c.key).collect();
            assert_eq!(keys, ["docs.command"]);
        }
    }

    #[test]
    fn lists_key_level_changes_with_masked_secrets() {
        let before = "model_provider = \"openai\"\nkeep = 1\n";
        let after = "model_provider = \"OpenAI\"\nkeep = 1\n\n[model_providers.OpenAI]\nbase_url = \"http://127.0.0.1:9090/v1\"\nexperimental_bearer_token = \"ag_local_abcdefghijklmnop\"\n";
        let changes = key_changes(ConfigFormat::Toml, Some(before), Some(after)).unwrap();
        let find = |key: &str| changes.iter().find(|c| c.key == key).unwrap();
        assert_eq!(find("model_provider").kind, KeyChangeKind::Changed);
        assert_eq!(find("model_provider").before.as_deref(), Some("openai"));
        let token = find("model_providers.OpenAI.experimental_bearer_token");
        assert!(token.is_secret);
        assert!(!token.after.as_deref().unwrap().contains("abcdefghijkl"));
        assert!(changes.iter().all(|c| c.key != "keep"));
    }

    #[test]
    fn same_masked_text_still_counts_as_changed() {
        let changes = key_changes(
            ConfigFormat::Env,
            Some("API_KEY=aaaa\n"),
            Some("API_KEY=bbbb\n"),
        )
        .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].before, changes[0].after);
    }

    #[test]
    fn unparseable_content_has_no_key_level_view() {
        assert!(key_changes(ConfigFormat::Json, Some("{ broken"), Some("{}")).is_none());
        assert!(key_changes(ConfigFormat::Text, Some("a"), Some("b")).is_none());
    }
}
