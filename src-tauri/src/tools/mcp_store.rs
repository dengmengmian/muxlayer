//! 四个客户端 MCP 配置的读写:归一成同一种结构比较,按各自的写法就地修改。
//!
//! 以客户端文件为真相源,不建数据库表。就地修改只动真正变化的字段 —— 我们不认识的
//! 字段、注释、其它 server 原样保留。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::errors::{codes, AppError};
use crate::tools::client_registry::ClientId;
use crate::tools::config_diff::toml_to_json;

pub const MCP_CLIENTS: [ClientId; 4] = [
    ClientId::Codex,
    ClientId::ClaudeCode,
    ClientId::Gemini,
    ClientId::OpenCode,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    Http,
    Sse,
    /// 既没有 command 也没有 url。
    Unknown,
}

/// 配置生效的范围。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpScope {
    /// 对该用户的所有项目生效。
    User,
    /// 只在一个项目里生效(Claude Code 的 local 作用域,也存在 `~/.claude.json`)。
    Project { path: String },
}

/// 归一后的一条 server 配置,含明文,只在后端内部流转。
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub transport: McpTransport,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
    pub is_enabled: bool,
    /// 没有归一的字段名(该客户端特有,如 timeout)。
    pub extra_fields: Vec<String>,
}

pub fn parse_client(id: &str) -> Result<ClientId, AppError> {
    ClientId::parse(id)
        .ok()
        .filter(|client| client.supports_mcp())
        .ok_or_else(|| {
            AppError::validation(
                "Unsupported MCP client. Expected codex, claude_code, gemini, or opencode",
            )
        })
}

pub fn config_path(home: &Path, client: ClientId) -> PathBuf {
    match client {
        ClientId::Codex => home.join(".codex").join("config.toml"),
        ClientId::Gemini => home.join(".gemini").join("settings.json"),
        ClientId::OpenCode => home.join(".config").join("opencode").join("opencode.json"),
        _ => home.join(".claude.json"),
    }
}

pub fn supports_enabled(client: ClientId) -> bool {
    matches!(client, ClientId::Codex | ClientId::OpenCode)
}

pub fn supports_cwd(client: ClientId) -> bool {
    matches!(client, ClientId::Codex | ClientId::Gemini)
}

// ── 归一 ───────────────────────────────────────────────────────

fn text(entry: &Value, key: &str) -> Option<String> {
    entry
        .get(key)
        .and_then(Value::as_str)
        .map(String::from)
        .filter(|s| !s.is_empty())
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| items.iter().map(scalar_text).collect())
        .unwrap_or_default()
}

fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(k, v)| (k.clone(), scalar_text(v)))
                .collect()
        })
        .unwrap_or_default()
}

/// 配置里偶尔把端口之类写成数字 / 布尔,按文本比较。
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl ServerConfig {
    pub fn from_entry(client: ClientId, entry: &Value) -> Self {
        let args = strings(entry.get("args"));
        // OpenCode 把命令和参数写在同一个数组里。
        let (command, args) = match strings(entry.get("command")).split_first() {
            Some((command, rest)) => (command.clone(), [rest, &args].concat()),
            None => (text(entry, "command").unwrap_or_default(), args),
        };
        let url = text(entry, "httpUrl").or_else(|| text(entry, "url"));
        let headers_key = if client == ClientId::Codex {
            "http_headers"
        } else {
            "headers"
        };
        let env = entry
            .get("env")
            .or_else(|| entry.get("environment"))
            .filter(|v| v.is_object());
        Self {
            transport: transport_of(client, entry, url.is_some(), !command.is_empty()),
            command,
            args,
            cwd: text(entry, "cwd"),
            url,
            headers: string_map(entry.get(headers_key)),
            env: string_map(env),
            is_enabled: entry.get("enabled").and_then(Value::as_bool) != Some(false),
            extra_fields: entry
                .as_object()
                .map(|map| {
                    map.keys()
                        .filter(|key| !is_modelled_field(client, key))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// 写进该客户端配置时应有的字段。`old` 决定沿用哪种等价写法。
    fn encode(&self, client: ClientId, old: Option<&Value>) -> Map<String, Value> {
        let mut out = Map::new();
        let is_remote = matches!(self.transport, McpTransport::Http | McpTransport::Sse);
        if is_remote {
            self.encode_remote(client, old, &mut out);
        } else if client == ClientId::OpenCode {
            let mut line = vec![self.command.clone()];
            line.extend(self.args.iter().cloned());
            out.insert("type".into(), "local".into());
            out.insert("command".into(), line.into());
        } else {
            out.insert("command".into(), self.command.clone().into());
            out.insert("args".into(), self.args.clone().into());
        }
        if !self.env.is_empty() {
            let key = if client == ClientId::OpenCode {
                "environment"
            } else {
                "env"
            };
            out.insert(key.into(), object(&self.env));
        }
        if let Some(cwd) = self.cwd.as_ref().filter(|_| supports_cwd(client)) {
            out.insert("cwd".into(), cwd.clone().into());
        }
        if supports_enabled(client) && !self.is_enabled {
            out.insert("enabled".into(), false.into());
        }
        out
    }

    fn encode_remote(&self, client: ClientId, old: Option<&Value>, out: &mut Map<String, Value>) {
        let url = Value::from(self.url.clone().unwrap_or_default());
        let is_sse = self.transport == McpTransport::Sse;
        match client {
            ClientId::ClaudeCode => {
                out.insert("type".into(), if is_sse { "sse" } else { "http" }.into());
                out.insert("url".into(), url);
            }
            ClientId::OpenCode => {
                out.insert("type".into(), "remote".into());
                out.insert("url".into(), url);
            }
            ClientId::Gemini => {
                // Gemini 两种写法:httpUrl,或 url + type = "http"。
                let has_typed_url = old.is_some_and(|o| o.get("type").is_some());
                if has_typed_url {
                    out.insert("type".into(), if is_sse { "sse" } else { "http" }.into());
                    out.insert("url".into(), url);
                } else if is_sse {
                    out.insert("url".into(), url);
                } else {
                    out.insert("httpUrl".into(), url);
                }
            }
            _ => {
                out.insert("url".into(), url);
            }
        }
        if !self.headers.is_empty() {
            let key = if client == ClientId::Codex {
                "http_headers"
            } else {
                "headers"
            };
            out.insert(key.into(), object(&self.headers));
        }
    }

    /// 与另一份配置不同的字段名(不含作用域、不含各客户端特有字段)。
    pub fn differing_fields(&self, other: &Self) -> Vec<String> {
        let mut out = Vec::new();
        let mut check = |name: &str, is_same: bool| {
            if !is_same {
                out.push(name.to_string());
            }
        };
        check("transport", self.transport == other.transport);
        check("command", self.command == other.command);
        check("args", self.args == other.args);
        check("cwd", self.cwd == other.cwd);
        check("url", self.url == other.url);
        for (prefix, mine, theirs) in [
            ("headers", &self.headers, &other.headers),
            ("env", &self.env, &other.env),
        ] {
            let keys: std::collections::BTreeSet<_> = mine.keys().chain(theirs.keys()).collect();
            for key in keys {
                check(&format!("{prefix}.{key}"), mine.get(key) == theirs.get(key));
            }
        }
        out
    }
}

fn object(map: &BTreeMap<String, String>) -> Value {
    Value::Object(
        map.iter()
            .map(|(k, v)| (k.clone(), v.clone().into()))
            .collect(),
    )
}

fn transport_of(client: ClientId, entry: &Value, has_url: bool, has_command: bool) -> McpTransport {
    match entry.get("type").and_then(Value::as_str) {
        Some("http" | "streamable-http" | "streamable_http" | "remote") => McpTransport::Http,
        Some("sse") => McpTransport::Sse,
        Some("stdio" | "local") => McpTransport::Stdio,
        _ if has_url && client == ClientId::Gemini && entry.get("httpUrl").is_none() => {
            McpTransport::Sse
        }
        _ if has_url => McpTransport::Http,
        _ if has_command => McpTransport::Stdio,
        _ => McpTransport::Unknown,
    }
}

fn is_modelled_field(client: ClientId, key: &str) -> bool {
    match key {
        "command" | "args" | "env" | "url" => true,
        "cwd" => supports_cwd(client),
        "enabled" => supports_enabled(client),
        "http_headers" => client == ClientId::Codex,
        "type" | "headers" => client != ClientId::Codex,
        "httpUrl" => client == ClientId::Gemini,
        "environment" => client == ClientId::OpenCode,
        _ => false,
    }
}

/// 就地修改的一步;`value = None` 表示删除。路径最多两层(如 env.TOKEN)。
struct FieldEdit {
    path: Vec<String>,
    value: Option<Value>,
}

/// 只列出真正变化的字段:未变的一律不碰,保留原来的写法。
fn field_edits(client: ClientId, old: Option<&Value>, new: &ServerConfig) -> Vec<FieldEdit> {
    let before = old
        .map(|entry| ServerConfig::from_entry(client, entry).encode(client, old))
        .unwrap_or_default();
    let after = new.encode(client, old);
    let edit = |path: &[&str], value: Option<&Value>| FieldEdit {
        path: path.iter().map(|s| s.to_string()).collect(),
        value: value.cloned(),
    };
    let mut edits = Vec::new();
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        edits.push(edit(&[key], None));
    }
    for (key, value) in &after {
        match (before.get(key), value) {
            (Some(old_value), _) if old_value == value => {}
            (Some(Value::Object(old_map)), Value::Object(new_map)) => {
                for gone in old_map.keys().filter(|k| !new_map.contains_key(*k)) {
                    edits.push(edit(&[key, gone], None));
                }
                for (name, item) in new_map {
                    if old_map.get(name) != Some(item) {
                        edits.push(edit(&[key, name], Some(item)));
                    }
                }
            }
            _ => edits.push(edit(&[key], Some(value))),
        }
    }
    edits
}

// ── 文档 ───────────────────────────────────────────────────────

enum Document {
    Toml(Box<toml_edit::DocumentMut>),
    Json(Value),
}

/// 一个客户端的 MCP 配置文件。
pub struct McpConfigFile {
    pub client: ClientId,
    pub path: PathBuf,
    /// 磁盘原文;`None` = 文件不存在。
    pub original: Option<String>,
    document: Document,
}

fn parse_error(client: ClientId, detail: impl std::fmt::Display) -> AppError {
    AppError::new(
        codes::MCP_CONFIG_PARSE_ERROR,
        format!(
            "Cannot parse {} MCP config: {detail}",
            client.display_name()
        ),
    )
}

impl McpConfigFile {
    pub fn open(home: &Path, client: ClientId) -> Result<Self, AppError> {
        Self::open_at(client, config_path(home, client))
    }

    pub fn open_at(client: ClientId, path: PathBuf) -> Result<Self, AppError> {
        let original =
            crate::tools::client_files::read_optional(&path, codes::MCP_CONFIG_PARSE_ERROR)?;
        let document = Self::parse(client, original.as_deref().unwrap_or_default())?;
        Ok(Self {
            client,
            path,
            original,
            document,
        })
    }

    fn parse(client: ClientId, content: &str) -> Result<Document, AppError> {
        if client == ClientId::Codex {
            // 只取 message():完整错误会带出错那一行原文,可能含密钥。
            return content
                .parse::<toml_edit::DocumentMut>()
                .map(|doc| Document::Toml(Box::new(doc)))
                .map_err(|e| parse_error(client, e.message()));
        }
        if content.trim().is_empty() {
            return Ok(Document::Json(Value::Object(Map::new())));
        }
        let value: Value = serde_json::from_str(content).map_err(|e| parse_error(client, e))?;
        if !value.is_object() {
            return Err(parse_error(client, "the top level must be an object"));
        }
        Ok(Document::Json(value))
    }

    /// server 所在对象在文档里的位置。
    fn location(&self, scope: &McpScope) -> Result<Vec<String>, AppError> {
        let key = |parts: &[&str]| Ok(parts.iter().map(|s| s.to_string()).collect());
        match (scope, self.client) {
            (McpScope::User, ClientId::Codex) => key(&["mcp_servers"]),
            // OpenCode 早期版本多套了一层 servers。
            (McpScope::User, ClientId::OpenCode) if self.has_nested_servers() => {
                key(&["mcp", "servers"])
            }
            (McpScope::User, ClientId::OpenCode) => key(&["mcp"]),
            (McpScope::User, _) => key(&["mcpServers"]),
            (McpScope::Project { path }, ClientId::ClaudeCode) => {
                key(&["projects", path, "mcpServers"])
            }
            (McpScope::Project { .. }, _) => Err(AppError::validation(format!(
                "{} has no project scope in its user configuration",
                self.client.display_name()
            ))),
        }
    }

    fn has_nested_servers(&self) -> bool {
        match &self.document {
            Document::Json(json) => json.pointer("/mcp/servers").is_some_and(|servers| {
                // 真有一个叫 servers 的 server 时,它自己带 command / url。
                servers.is_object()
                    && servers.get("command").is_none()
                    && servers.get("url").is_none()
            }),
            Document::Toml(_) => false,
        }
    }

    /// 某个位置的对象,转成 JSON 只读视图。类型不对(不是表)算解析错误。
    fn object_at(&self, location: &[String]) -> Result<Option<Map<String, Value>>, AppError> {
        let found = match &self.document {
            Document::Json(json) => location.iter().try_fold(json, |v, key| v.get(key)).cloned(),
            Document::Toml(doc) => location
                .iter()
                .try_fold(doc.as_item(), |item, key| item.get(key))
                .map(toml_to_json),
        };
        match found {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Object(map)) => Ok(Some(map)),
            Some(_) => Err(parse_error(
                self.client,
                format!("{} must be a table", location.join(".")),
            )),
        }
    }

    fn scopes(&self) -> Vec<McpScope> {
        let mut scopes = vec![McpScope::User];
        if let (ClientId::ClaudeCode, Document::Json(json)) = (self.client, &self.document) {
            let projects = json.get("projects").and_then(Value::as_object);
            scopes.extend(
                projects
                    .into_iter()
                    .flatten()
                    .filter(|(_, project)| {
                        project
                            .get("mcpServers")
                            .and_then(Value::as_object)
                            .is_some_and(|servers| !servers.is_empty())
                    })
                    .map(|(path, _)| McpScope::Project { path: path.clone() }),
            );
        }
        scopes
    }

    /// 文件里的全部 server(所有作用域)。
    pub fn servers(&self) -> Result<Vec<(McpScope, String, ServerConfig)>, AppError> {
        let mut out = Vec::new();
        for scope in self.scopes() {
            let entries = self.object_at(&self.location(&scope)?)?.unwrap_or_default();
            for (name, entry) in entries.iter().filter(|(_, entry)| entry.is_object()) {
                let config = ServerConfig::from_entry(self.client, entry);
                out.push((scope.clone(), name.clone(), config));
            }
        }
        Ok(out)
    }

    fn entry(&self, scope: &McpScope, name: &str) -> Result<Option<Value>, AppError> {
        Ok(self
            .object_at(&self.location(scope)?)?
            .and_then(|map| map.get(name).cloned()))
    }

    pub fn get(&self, scope: &McpScope, name: &str) -> Result<Option<ServerConfig>, AppError> {
        Ok(self
            .entry(scope, name)?
            .map(|entry| ServerConfig::from_entry(self.client, &entry)))
    }

    pub fn require(&self, scope: &McpScope, name: &str) -> Result<ServerConfig, AppError> {
        self.get(scope, name)?.ok_or_else(|| {
            AppError::not_found(&format!("{} MCP server", self.client.display_name()), name)
        })
    }

    /// 写入一条 server;已存在时只改变化的字段。
    pub fn set(
        &mut self,
        scope: &McpScope,
        name: &str,
        config: &ServerConfig,
    ) -> Result<(), AppError> {
        let old = self.entry(scope, name)?;
        let edits = field_edits(self.client, old.as_ref(), config);
        let mut location = self.location(scope)?;
        if let McpScope::Project { path } = scope {
            // 不替 Claude Code 凭空登记一个项目。
            if self.object_at(&location[..2])?.is_none() {
                return Err(AppError::not_found("Claude Code project", path));
            }
        }
        // 校验沿途已有的值都是表,否则下面会覆盖用户的数据。
        for depth in 1..=location.len() {
            self.object_at(&location[..depth])?;
        }
        location.push(name.to_string());
        for edit in edits {
            let mut path = location.clone();
            path.extend(edit.path);
            match (&mut self.document, edit.value) {
                (Document::Json(json), Some(value)) => json_set(json, &path, value),
                (Document::Json(json), None) => drop(json_remove(json, &path)),
                (Document::Toml(doc), Some(value)) => toml_set(doc, &path, &value),
                (Document::Toml(doc), None) => drop(toml_remove(doc, &path)),
            }
        }
        Ok(())
    }

    pub fn remove(&mut self, scope: &McpScope, name: &str) -> Result<bool, AppError> {
        if self.entry(scope, name)?.is_none() {
            return Ok(false);
        }
        let mut path = self.location(scope)?;
        path.push(name.to_string());
        Ok(match &mut self.document {
            Document::Json(json) => json_remove(json, &path).is_some(),
            Document::Toml(doc) => toml_remove(doc, &path).is_some(),
        })
    }

    /// 改名:条目整体搬过去,里面的字段(含不认识的)一个不动。
    pub fn rename(&mut self, scope: &McpScope, old: &str, new: &str) -> Result<(), AppError> {
        self.require(scope, old)?;
        if self.entry(scope, new)?.is_some() {
            return Err(AppError::validation(format!(
                "MCP server '{new}' already exists for client {}",
                self.client.as_str()
            )));
        }
        let location = self.location(scope)?;
        let path = |name: &str| {
            let mut path = location.clone();
            path.push(name.to_string());
            path
        };
        match &mut self.document {
            Document::Json(json) => {
                if let Some(entry) = json_remove(json, &path(old)) {
                    json_set(json, &path(new), entry);
                }
            }
            Document::Toml(doc) => {
                if let Some(entry) = toml_remove(doc, &path(old)) {
                    if let Some(servers) = toml_table(doc, &location) {
                        servers.insert(new, entry);
                    }
                }
            }
        }
        Ok(())
    }

    /// 修改后的文件全文。
    pub fn render(&self) -> Result<String, AppError> {
        match &self.document {
            Document::Toml(doc) => Ok(doc.to_string()),
            Document::Json(json) => serde_json::to_string_pretty(json)
                .map(|text| format!("{text}\n"))
                .map_err(|e| AppError::internal(format!("serialize MCP JSON: {e}"))),
        }
    }

    /// 文件中只与 MCP 有关的部分。`~/.claude.json` 里还有登录状态和会话记录,而且
    /// Claude Code 随时在改 —— 指纹和备份都只覆盖这一部分。
    pub fn section(&self) -> Value {
        match &self.document {
            Document::Toml(doc) => doc.get("mcp_servers").map_or(Value::Null, toml_to_json),
            Document::Json(json) => {
                let key = if self.client == ClientId::OpenCode {
                    "mcp"
                } else {
                    "mcpServers"
                };
                let mut section = Map::new();
                if let Some(servers) = json.get(key) {
                    section.insert(key.to_string(), servers.clone());
                }
                let projects: Map<String, Value> = self
                    .scopes()
                    .into_iter()
                    .filter_map(|scope| match scope {
                        McpScope::User => None,
                        McpScope::Project { path } => {
                            let servers = json.get("projects")?.get(&path)?.get("mcpServers")?;
                            Some((path, serde_json::json!({ "mcpServers": servers })))
                        }
                    })
                    .collect();
                if !projects.is_empty() {
                    section.insert("projects".into(), projects.into());
                }
                section.into()
            }
        }
    }

    /// 备份用的 MCP 部分原文(Codex 保留 TOML 写法与注释)。
    pub fn section_text(&self) -> String {
        match &self.document {
            Document::Json(_) => self.section().to_string(),
            Document::Toml(doc) => {
                let mut out = toml_edit::DocumentMut::new();
                if let Some(servers) = doc.get("mcp_servers") {
                    out.insert("mcp_servers", servers.clone());
                }
                out.to_string()
            }
        }
    }

    /// 把 MCP 部分整体换成备份里的内容,文件其余部分不动。
    pub fn restore_section(&mut self, saved: &str) -> Result<(), AppError> {
        let saved = Self::parse(self.client, saved)?;
        let scopes = self.scopes();
        match (&mut self.document, saved) {
            (Document::Toml(doc), Document::Toml(mut saved)) => {
                match saved.remove("mcp_servers") {
                    Some(servers) => doc.insert("mcp_servers", servers),
                    None => doc.remove("mcp_servers"),
                };
            }
            (Document::Json(json), Document::Json(saved)) => {
                let key = if self.client == ClientId::OpenCode {
                    "mcp"
                } else {
                    "mcpServers"
                };
                match saved.get(key) {
                    Some(servers) => json_set(json, &[key.to_string()], servers.clone()),
                    None => drop(json_remove(json, &[key.to_string()])),
                }
                for scope in scopes {
                    if let McpScope::Project { path } = scope {
                        let path = ["projects".to_string(), path, "mcpServers".to_string()];
                        json_set(json, &path, Value::Object(Map::new()));
                    }
                }
                let projects = saved.get("projects").and_then(Value::as_object);
                for (project, content) in projects.into_iter().flatten() {
                    if let Some(servers) = content.get("mcpServers") {
                        let path = [
                            "projects".to_string(),
                            project.clone(),
                            "mcpServers".to_string(),
                        ];
                        json_set(json, &path, servers.clone());
                    }
                }
            }
            _ => {
                return Err(AppError::internal(
                    "MCP backup format does not match the client",
                ))
            }
        }
        Ok(())
    }
}

// ── 按路径改 JSON / TOML ───────────────────────────────────────

fn json_set(root: &mut Value, path: &[String], value: Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut current = root;
    for key in parents {
        if !current.is_object() {
            *current = Value::Object(Map::new());
        }
        current = &mut current[key.as_str()];
    }
    if !current.is_object() {
        *current = Value::Object(Map::new());
    }
    current[last.as_str()] = value;
}

fn json_remove(root: &mut Value, path: &[String]) -> Option<Value> {
    let (last, parents) = path.split_last()?;
    parents
        .iter()
        .try_fold(root, |value, key| value.get_mut(key))?
        .as_object_mut()?
        .remove(last)
}

/// 取已有的表(普通表或内联表)。
fn toml_table<'a>(
    doc: &'a mut toml_edit::DocumentMut,
    path: &[String],
) -> Option<&'a mut dyn toml_edit::TableLike> {
    let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for key in path {
        table = table.get_mut(key)?.as_table_like_mut()?;
    }
    Some(table)
}

fn toml_set(doc: &mut toml_edit::DocumentMut, path: &[String], value: &Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for (depth, key) in parents.iter().enumerate() {
        let is_missing = table
            .get(key)
            .is_none_or(|item| item.as_table_like().is_none());
        if is_missing {
            let mut created = toml_edit::Table::new();
            // 最外层只是容器,不单独输出 `[mcp_servers]`。
            created.set_implicit(depth == 0);
            table.insert(key, toml_edit::Item::Table(created));
        }
        let Some(next) = table.get_mut(key).and_then(|item| item.as_table_like_mut()) else {
            return;
        };
        table = next;
    }
    let item = match value {
        // env / headers 写成子表,与 Codex 文档的写法一致。
        Value::Object(map) => {
            let mut child = toml_edit::Table::new();
            for (key, value) in map {
                child.insert(key, toml_edit::Item::Value(json_to_toml(value)));
            }
            toml_edit::Item::Table(child)
        }
        other => toml_edit::Item::Value(json_to_toml(other)),
    };
    match (table.get_mut(last), item) {
        // 保留行尾注释等修饰。
        (Some(toml_edit::Item::Value(existing)), toml_edit::Item::Value(mut new)) => {
            *new.decor_mut() = existing.decor().clone();
            *existing = new;
        }
        (_, item) => drop(table.insert(last, item)),
    }
}

fn toml_remove(doc: &mut toml_edit::DocumentMut, path: &[String]) -> Option<toml_edit::Item> {
    let (last, parents) = path.split_last()?;
    toml_table(doc, parents)?.remove(last)
}

fn json_to_toml(value: &Value) -> toml_edit::Value {
    match value {
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => n
            .as_i64()
            .map(toml_edit::Value::from)
            .unwrap_or_else(|| n.as_f64().unwrap_or_default().into()),
        Value::Array(items) => toml_edit::Value::Array(items.iter().map(json_to_toml).collect()),
        Value::String(s) => s.as_str().into(),
        other => other.to_string().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(client: ClientId, content: &str) -> McpConfigFile {
        McpConfigFile {
            client,
            path: PathBuf::from("/x"),
            original: Some(content.to_string()),
            document: McpConfigFile::parse(client, content).unwrap(),
        }
    }

    const USER: McpScope = McpScope::User;

    /// 同一个远程 server 在四个客户端里的写法不同,归一后必须相等。
    #[test]
    fn equivalent_remote_servers_normalise_to_the_same_config() {
        let samples = [
            (ClientId::Codex, "[mcp_servers.s]\nurl = \"https://m.example/mcp\"\nhttp_headers = { X-Team = \"a\" }\n"),
            (ClientId::ClaudeCode, r#"{"mcpServers":{"s":{"type":"http","url":"https://m.example/mcp","headers":{"X-Team":"a"}}}}"#),
            (ClientId::Gemini, r#"{"mcpServers":{"s":{"httpUrl":"https://m.example/mcp","headers":{"X-Team":"a"}}}}"#),
            (ClientId::OpenCode, r#"{"mcp":{"s":{"type":"remote","url":"https://m.example/mcp","headers":{"X-Team":"a"}}}}"#),
        ];
        let configs: Vec<ServerConfig> = samples
            .iter()
            .map(|(client, text)| file(*client, text).require(&USER, "s").unwrap())
            .collect();
        for config in &configs {
            assert_eq!(config.transport, McpTransport::Http);
            assert!(
                config.differing_fields(&configs[0]).is_empty(),
                "{config:?}"
            );
            assert!(config.extra_fields.is_empty(), "{config:?}");
        }
        // 写进每个客户端再读回来也不变。
        for (client, _) in samples {
            let mut empty = file(client, "");
            empty.set(&USER, "s", &configs[0]).unwrap();
            let again = file(client, &empty.render().unwrap());
            let config = again.require(&USER, "s").unwrap();
            assert!(
                config.differing_fields(&configs[0]).is_empty(),
                "{client:?}"
            );
        }
    }

    #[test]
    fn editing_one_field_leaves_everything_else_verbatim() {
        let text = "# top\n[mcp_servers.a] # about a\ncommand = \"x\" # cmd\nargs = [ \"1\" ]\ntool_timeout_sec = 9\nenv = { PORT = 80, TOKEN = \"t\" }\n\n[mcp_servers.b]\nurl = \"https://b\"\n";
        let mut doc = file(ClientId::Codex, text);
        let mut config = doc.require(&USER, "a").unwrap();
        config.command = "y".into();
        doc.set(&USER, "a", &config).unwrap();
        assert_eq!(doc.render().unwrap(), text.replace("\"x\"", "\"y\""));
    }

    #[test]
    fn switching_transport_drops_only_the_old_transport_fields() {
        let mut doc = file(
            ClientId::ClaudeCode,
            r#"{"mcpServers":{"s":{"command":"x","args":["1"],"timeout":5}}}"#,
        );
        let mut config = doc.require(&USER, "s").unwrap();
        config.transport = McpTransport::Sse;
        config.url = Some("https://s".into());
        doc.set(&USER, "s", &config).unwrap();
        let entry = doc.entry(&USER, "s").unwrap().unwrap();
        assert_eq!(
            entry,
            serde_json::json!({"type": "sse", "url": "https://s", "timeout": 5})
        );
    }

    #[test]
    fn rename_moves_the_whole_entry_including_unknown_fields() {
        let mut doc = file(
            ClientId::Codex,
            "[mcp_servers.a]\nurl = \"https://a\"\nbearer_token_env_var = \"T\"\n\n[mcp_servers.a.http_headers]\nX = \"1\"\n\n[mcp_servers.b]\ncommand = \"b\"\n",
        );
        doc.rename(&USER, "a", "c").unwrap();
        let again = file(ClientId::Codex, &doc.render().unwrap());
        assert!(again.get(&USER, "a").unwrap().is_none());
        let moved = again.require(&USER, "c").unwrap();
        assert_eq!(moved.headers["X"], "1");
        assert_eq!(moved.extra_fields, vec!["bearer_token_env_var"]);
        assert!(again.get(&USER, "b").unwrap().is_some());
    }

    #[test]
    fn project_scope_is_separate_from_user_scope() {
        let mut doc = file(
            ClientId::ClaudeCode,
            r#"{"mcpServers":{"s":{"command":"user"}},"projects":{"/p":{"history":[1],"mcpServers":{"s":{"command":"local"}}}}}"#,
        );
        let project = McpScope::Project { path: "/p".into() };
        assert_eq!(doc.servers().unwrap().len(), 2);
        assert!(doc.remove(&project, "s").unwrap());
        assert_eq!(doc.require(&USER, "s").unwrap().command, "user");
        assert!(doc.render().unwrap().contains("history"));
        let missing = McpScope::Project { path: "/q".into() };
        let config = doc.require(&USER, "s").unwrap();
        assert!(doc.set(&missing, "s", &config).is_err());
    }

    #[test]
    fn section_restore_keeps_the_rest_of_the_file() {
        for (client, before, after) in [
            (
                ClientId::ClaudeCode,
                r#"{"mcpServers":{"a":{"command":"1"}},"projects":{"/p":{"mcpServers":{"l":{"command":"l"}}}}}"#,
                r#"{"login":"new","projects":{"/p":{"cost":3}}}"#,
            ),
            (
                ClientId::Codex,
                "[mcp_servers.a]\ncommand = \"1\" # mine\n",
                "model = \"new\"\n\n[mcp_servers.z]\ncommand = \"z\"\n",
            ),
        ] {
            let saved = file(client, before);
            let mut current = file(client, after);
            current.restore_section(&saved.section_text()).unwrap();
            assert_eq!(current.section(), saved.section());
            let text = current.render().unwrap();
            assert!(text.contains("new"), "{text}");
        }
    }
}
