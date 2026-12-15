//! 现有界面使用的 MCP 命令:逐客户端列表、表单编辑、导入导出。
//!
//! 只覆盖用户级作用域。读写都走 `mcp_store` / `mcp_change`,这里只做旧数据形态的转换;
//! env 只返回 key 名,不外泄 value。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::storage::db::DbPool;
use crate::tools::client_registry::ClientId;
use crate::tools::mcp_change::{
    execute_without_preview, validate_url, McpChangeRequest, McpLocation, McpServerDraft,
};
use crate::tools::mcp_store::{
    parse_client, McpConfigFile, McpScope, McpTransport, ServerConfig, MCP_CLIENTS,
};
use crate::tools::secret_mask;

/// 一条 MCP server 配置(跨客户端归一后的形态)。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub command: String,
    /// 密钥参数已脱敏;编辑时原样传回即保留原值。
    pub args: Vec<String>,
    /// 远程 server 的地址(已脱敏)。
    pub url: Option<String>,
    pub headers: Vec<McpEnvVar>,
    /// 只暴露 env 元数据,value 不返回(常含敏感 token)。
    pub env: Vec<McpEnvVar>,
    pub enabled_clients: Vec<String>,
    pub sources: Vec<McpServerSource>,
    pub validation: McpValidationState,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpEnvVar {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub is_sensitive: bool,
    pub has_value: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpServerSource {
    pub client: String,
    pub source: String,
    pub config_path: String,
    pub raw_name: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpValidationState {
    pub status: String,
    pub issues: Vec<McpValidationIssue>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpValidationIssue {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
pub struct UpsertMcpServerInput {
    pub client: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<McpEnvInput>,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
pub struct RenameMcpServerInput {
    pub client: String,
    pub old_name: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<McpEnvInput>,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
pub struct McpEnvInput {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct SyncMcpServerInput {
    pub from_client: String,
    pub name: String,
    #[serde(default)]
    pub to_clients: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpExport {
    pub version: u32,
    pub servers: Vec<McpExportServer>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpExportServer {
    pub name: String,
    /// 旧导出文件没有这几个字段:缺省按 stdio 处理。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<McpTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<McpExportEnv>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// 只有支持启用开关的客户端才导出。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_enabled: Option<bool>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<McpExportEnv>,
    #[serde(default)]
    pub clients: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpExportEnv {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub has_value: bool,
    pub is_sensitive: bool,
}

fn home() -> Result<PathBuf, AppError> {
    crate::fsutil::home_dir()
}

/// 汇总所有客户端的 MCP server。
pub fn list_all() -> Result<Vec<McpServer>, AppError> {
    Ok(list_all_from_home(&home()?))
}

/// 读不出来的客户端以 `__config__` 条目上报,不静默当成「没有 MCP」。
fn list_all_from_home(home: &Path) -> Vec<McpServer> {
    MCP_CLIENTS
        .into_iter()
        .flat_map(|client| list_client(home, client))
        .collect()
}

fn list_client(home: &Path, client: ClientId) -> Vec<McpServer> {
    let path = crate::tools::mcp_store::config_path(home, client);
    let path = path.to_string_lossy();
    match McpConfigFile::open(home, client).and_then(|file| file.servers()) {
        Err(error) => vec![config_error_server(client, &path, error.message)],
        Ok(servers) => servers
            .into_iter()
            .filter(|(scope, ..)| *scope == McpScope::User)
            .map(|(_, name, config)| server(client, &path, &name, &config))
            .collect(),
    }
}

fn read_back(home: &Path, client: ClientId, name: &str) -> Result<McpServer, AppError> {
    let config = McpConfigFile::open(home, client)?.require(&McpScope::User, name)?;
    let path = crate::tools::mcp_store::config_path(home, client);
    Ok(server(client, &path.to_string_lossy(), name, &config))
}

fn user_location(client: ClientId) -> McpLocation {
    McpLocation {
        client,
        scope: McpScope::User,
    }
}

/// 旧表单只有 command / args / env。命令留空说明编辑的是远程 server,地址等保持不变。
fn form_draft(command: String, args: Vec<String>, env: Vec<McpEnvInput>) -> McpServerDraft {
    let has_command = !command.trim().is_empty();
    McpServerDraft {
        transport: has_command.then_some(McpTransport::Stdio),
        command: has_command.then_some(command),
        args: has_command.then_some(args),
        env: Some(env),
        ..Default::default()
    }
}

pub fn upsert(db: &DbPool, input: UpsertMcpServerInput) -> Result<McpServer, AppError> {
    upsert_at(&home()?, db, input)
}

fn upsert_at(home: &Path, db: &DbPool, input: UpsertMcpServerInput) -> Result<McpServer, AppError> {
    let client = parse_client(&input.client)?;
    let request = McpChangeRequest::Upsert {
        location: user_location(client),
        name: input.name.clone(),
        draft: form_draft(input.command, input.args, input.env),
    };
    execute_without_preview(home, db, &request)?;
    read_back(home, client, &input.name)
}

pub fn delete(db: &DbPool, client: &str, name: &str) -> Result<bool, AppError> {
    delete_at(&home()?, db, client, name)
}

fn delete_at(home: &Path, db: &DbPool, client: &str, name: &str) -> Result<bool, AppError> {
    if name.trim().is_empty() {
        return Err(AppError::validation("MCP server name is required"));
    }
    let client = parse_client(client)?;
    let is_present = McpConfigFile::open(home, client)?
        .get(&McpScope::User, name)?
        .is_some();
    if is_present {
        let request = McpChangeRequest::Delete {
            location: user_location(client),
            name: name.to_string(),
        };
        execute_without_preview(home, db, &request)?;
    }
    Ok(is_present)
}

/// 改名并保存表单;条目里表单没有的字段原样保留。
pub fn rename(db: &DbPool, input: RenameMcpServerInput) -> Result<McpServer, AppError> {
    rename_at(&home()?, db, input)
}

fn rename_at(home: &Path, db: &DbPool, input: RenameMcpServerInput) -> Result<McpServer, AppError> {
    let old_name = input.old_name.trim();
    if old_name.is_empty() {
        return Err(AppError::validation("Original MCP server name is required"));
    }
    let client = parse_client(&input.client)?;
    let name = input.name.trim().to_string();
    let request = McpChangeRequest::Rename {
        location: user_location(client),
        name: old_name.to_string(),
        new_name: name.clone(),
        draft: form_draft(input.command, input.args, input.env),
    };
    execute_without_preview(home, db, &request)?;
    read_back(home, client, &name)
}

pub fn sync(db: &DbPool, input: SyncMcpServerInput) -> Result<Vec<McpServer>, AppError> {
    sync_at(&home()?, db, input)
}

fn sync_at(
    home: &Path,
    db: &DbPool,
    input: SyncMcpServerInput,
) -> Result<Vec<McpServer>, AppError> {
    let source = parse_client(&input.from_client)?;
    let targets = parse_clients(&input.to_clients)?;
    let request = McpChangeRequest::Sync {
        source: user_location(source),
        name: input.name.clone(),
        targets: targets.iter().copied().map(user_location).collect(),
    };
    execute_without_preview(home, db, &request)?;
    targets
        .into_iter()
        .filter(|client| *client != source)
        .map(|client| read_back(home, client, &input.name))
        .collect()
}

/// 去重后的客户端列表;含不支持的 id 则报错。
fn parse_clients(ids: &[String]) -> Result<Vec<ClientId>, AppError> {
    let mut clients = Vec::new();
    for id in ids {
        let client = parse_client(id)?;
        if !clients.contains(&client) {
            clients.push(client);
        }
    }
    Ok(clients)
}

pub fn export_config(include_secrets: bool) -> Result<String, AppError> {
    export_from_home(&home()?, include_secrets)
}

/// 任何一个客户端读不出来就报错:缺了一部分的导出文件看起来和完整的一样。
fn export_from_home(home: &Path, include_secrets: bool) -> Result<String, AppError> {
    let mut servers = Vec::new();
    for client in MCP_CLIENTS {
        for (scope, name, config) in McpConfigFile::open(home, client)?.servers()? {
            if scope == McpScope::User {
                servers.push(export_server(client, name, config, include_secrets));
            }
        }
    }
    serde_json::to_string_pretty(&McpExport {
        version: 1,
        servers,
    })
    .map_err(|e| AppError::internal(format!("serialize MCP export: {e}")))
}

fn export_server(
    client: ClientId,
    name: String,
    config: ServerConfig,
    include_secrets: bool,
) -> McpExportServer {
    let values = |items: std::collections::BTreeMap<String, String>| {
        items
            .into_iter()
            .map(|(key, value)| McpExportEnv {
                is_sensitive: secret_mask::is_sensitive_key(&key),
                has_value: !value.is_empty(),
                value: include_secrets.then_some(value),
                key,
            })
            .collect()
    };
    let is_stdio = config.transport == McpTransport::Stdio;
    McpExportServer {
        name,
        transport: (!is_stdio).then_some(config.transport),
        url: config.url.map(|url| {
            if include_secrets {
                url
            } else {
                secret_mask::mask_url(&url)
            }
        }),
        headers: values(config.headers),
        cwd: config.cwd,
        is_enabled: crate::tools::mcp_store::supports_enabled(client).then_some(config.is_enabled),
        command: config.command,
        args: if include_secrets {
            config.args
        } else {
            secret_mask::mask_args(&config.args)
        },
        env: values(config.env),
        clients: vec![client.as_str().to_string()],
    }
}

pub fn import_config(
    db: &DbPool,
    payload: &str,
    target_clients: Vec<String>,
) -> Result<Vec<McpServer>, AppError> {
    import_at(&home()?, db, payload, target_clients)
}

fn import_at(
    home: &Path,
    db: &DbPool,
    payload: &str,
    target_clients: Vec<String>,
) -> Result<Vec<McpServer>, AppError> {
    let targets = parse_clients(&target_clients)?;
    let request = McpChangeRequest::Import {
        payload: payload.to_string(),
        targets: targets.clone(),
    };
    execute_without_preview(home, db, &request)?;
    let export: McpExport = serde_json::from_str(payload)
        .map_err(|e| AppError::validation(format!("Invalid MCP export JSON: {e}")))?;
    let mut imported = Vec::new();
    for server in export.servers {
        let clients = if targets.is_empty() {
            parse_clients(&server.clients)?
        } else {
            targets.clone()
        };
        for client in clients {
            imported.push(read_back(home, client, &server.name)?);
        }
    }
    Ok(imported)
}

fn server(client: ClientId, config_path: &str, name: &str, config: &ServerConfig) -> McpServer {
    let values = |items: &std::collections::BTreeMap<String, String>| {
        items.iter().map(|(k, v)| env_var(k, v)).collect::<Vec<_>>()
    };
    let env = values(&config.env);
    McpServer {
        id: format!("{}:{name}", client.as_str()),
        name: name.to_string(),
        transport: match config.transport {
            McpTransport::Http => "http",
            McpTransport::Sse => "sse",
            McpTransport::Stdio | McpTransport::Unknown => "stdio",
        }
        .to_string(),
        validation: validate_server(name, config, &env),
        command: secret_mask::display("", &config.command),
        args: secret_mask::mask_args(&config.args),
        url: config.url.as_deref().map(secret_mask::mask_url),
        headers: values(&config.headers),
        env,
        enabled_clients: vec![client.as_str().to_string()],
        sources: vec![source(client, config_path, name)],
    }
}

fn source(client: ClientId, config_path: &str, name: &str) -> McpServerSource {
    McpServerSource {
        client: client.as_str().to_string(),
        source: "client_config".to_string(),
        config_path: config_path.to_string(),
        raw_name: name.to_string(),
    }
}

fn config_error_server(client: ClientId, config_path: &str, message: String) -> McpServer {
    McpServer {
        id: format!("{}:__config__", client.as_str()),
        name: "__config__".to_string(),
        transport: "stdio".to_string(),
        command: String::new(),
        args: Vec::new(),
        url: None,
        headers: Vec::new(),
        env: Vec::new(),
        enabled_clients: vec![client.as_str().to_string()],
        sources: vec![source(client, config_path, "__config__")],
        validation: McpValidationState {
            status: "invalid".to_string(),
            issues: vec![issue("client_config_invalid", &message, None)],
        },
    }
}

fn env_var(key: &str, value: &str) -> McpEnvVar {
    McpEnvVar {
        key: key.to_string(),
        value: None,
        is_sensitive: secret_mask::is_sensitive_key(key),
        has_value: !value.is_empty(),
    }
}

/// 一份配置里能确定的问题,返回编号。命令只写了名字的不查:从桌面启动的应用看不到终端里的
/// PATH,查了会把能用的也说成找不到。
pub(crate) fn certain_issue_codes(name: &str, config: &ServerConfig) -> Vec<String> {
    let env: Vec<McpEnvVar> = config.env.iter().map(|(k, v)| env_var(k, v)).collect();
    let is_bare_command = !config.command.contains('/') && !config.command.trim().is_empty();
    let mut codes: Vec<String> = validate_server(name, config, &env)
        .issues
        .into_iter()
        .map(|issue| issue.code)
        .filter(|code| !(is_bare_command && code == "command_not_found"))
        .collect();
    codes.dedup();
    codes
}

fn validate_server(name: &str, config: &ServerConfig, env: &[McpEnvVar]) -> McpValidationState {
    let command = config.command.as_str();
    let is_remote = matches!(config.transport, McpTransport::Http | McpTransport::Sse);
    let mut issues = Vec::new();
    let mut has_invalid_issue = false;
    if name.trim().is_empty() {
        issues.push(issue(
            "name_required",
            "MCP server name is required",
            Some("name"),
        ));
        has_invalid_issue = true;
    }
    if is_remote {
        if let Err(error) = validate_url(config.url.as_deref()) {
            issues.push(issue("url_invalid", &error.message, Some("url")));
            has_invalid_issue = true;
        }
    } else if command.trim().is_empty() {
        issues.push(issue(
            "command_required",
            "MCP server command is required",
            Some("command"),
        ));
        has_invalid_issue = true;
    } else if command.contains('/') {
        let path = PathBuf::from(command);
        if path.is_absolute() && !path.exists() {
            issues.push(issue(
                "command_not_found",
                "MCP server command path does not exist",
                Some("command"),
            ));
            has_invalid_issue = true;
        }
    } else if !command_in_path(command) {
        issues.push(issue(
            "command_not_found",
            "MCP server command was not found in PATH",
            Some("command"),
        ));
    }

    for item in env {
        if item.key.trim().is_empty() || item.key.contains('=') {
            issues.push(issue(
                "env_key_invalid",
                "MCP env key must be non-empty and must not contain '='",
                Some("env"),
            ));
            has_invalid_issue = true;
        }
        if !item.has_value {
            issues.push(issue(
                "env_value_missing",
                "MCP env value is missing",
                Some("env"),
            ));
        }
    }

    let status = if has_invalid_issue {
        "invalid"
    } else if issues.is_empty() {
        "valid"
    } else {
        "warning"
    };

    McpValidationState {
        status: status.to_string(),
        issues,
    }
}

fn issue(code: &str, message: &str, field: Option<&str>) -> McpValidationIssue {
    McpValidationIssue {
        code: code.to_string(),
        message: message.to_string(),
        field: field.map(String::from),
    }
}

fn command_in_path(command: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    let dirs: Vec<PathBuf> = std::env::split_paths(&paths).collect();
    command_in_dirs(command, &dirs, &path_extensions())
}

/// Windows 上 `npx` 实际是 `npx.cmd`,需要按 PATHEXT 逐个补扩展名查找;
/// 其它平台只按原名查找。
fn path_extensions() -> Vec<String> {
    if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            .split(';')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        Vec::new()
    }
}

fn command_in_dirs(command: &str, dirs: &[PathBuf], extensions: &[String]) -> bool {
    dirs.iter().any(|dir| {
        dir.join(command).is_file()
            || extensions.iter().any(|ext| {
                dir.join(format!("{command}{ext}")).is_file()
                    || dir
                        .join(format!("{command}{}", ext.to_ascii_lowercase()))
                        .is_file()
            })
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::tools::mcp_change::tests::database;

    // 生产入口都带数据库(写前备份);用例只关心文件内容。
    fn upsert_in_home(home: &Path, input: UpsertMcpServerInput) -> Result<McpServer, AppError> {
        upsert_at(home, &database(), input)
    }

    fn delete_in_home(home: &Path, client: &str, name: &str) -> Result<bool, AppError> {
        delete_at(home, &database(), client, name)
    }

    fn rename_in_home(home: &Path, input: RenameMcpServerInput) -> Result<McpServer, AppError> {
        rename_at(home, &database(), input)
    }

    fn sync_in_home(home: &Path, input: SyncMcpServerInput) -> Result<Vec<McpServer>, AppError> {
        sync_at(home, &database(), input)
    }

    fn import_in_home(
        home: &Path,
        payload: &str,
        targets: Vec<String>,
    ) -> Result<Vec<McpServer>, AppError> {
        import_at(home, &database(), payload, targets)
    }

    #[test]
    fn command_lookup_honours_path_extensions() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("npx.cmd"), "@echo off").unwrap();
        let dirs = vec![temp.path().to_path_buf()];
        assert!(!command_in_dirs("npx", &dirs, &[]));
        assert!(command_in_dirs(
            "npx",
            &dirs,
            &[".EXE".to_string(), ".CMD".to_string()]
        ));
        assert!(command_in_dirs("npx.cmd", &dirs, &[]));
        assert!(!command_in_dirs("uvx", &dirs, &[".CMD".to_string()]));
    }

    #[test]
    fn home_falls_back_to_userprofile_on_windows_style_env() {
        // Windows 没有 HOME,home() 返回空路径 → MCP 配置(~/.codex/config.toml
        // 等)读取全部失败。
        crate::test_utils::with_windows_style_home(|fake| {
            assert!(home().unwrap().starts_with(fake));
        });
    }

    /// 回归:~/.claude.json 读不出来(权限 / 非 UTF-8)时,旧代码把它当 "{}" 写回,
    /// 用户的 oauthAccount / projects 全丢。现在必须报错且文件原样不动。
    #[test]
    fn upsert_claude_refuses_to_overwrite_unreadable_config() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(".claude.json");
        let original: &[u8] = b"{\"oauthAccount\":{\"id\":1},\"projects\":{}} \xff";
        fs::write(&path, original).unwrap();
        let err = upsert_in_home(
            temp.path(),
            UpsertMcpServerInput {
                client: "claude_code".to_string(),
                name: "pencil".to_string(),
                command: "/bin/echo".to_string(),
                args: vec![],
                env: vec![],
            },
        );
        assert!(err.is_err(), "unreadable config must abort the write");
        assert_eq!(
            fs::read(&path).unwrap(),
            original,
            "file must stay untouched"
        );
    }

    #[test]
    fn upsert_json_and_opencode_refuse_to_overwrite_unreadable_config() {
        let temp = tempfile::tempdir().unwrap();
        let gemini = temp.path().join(".gemini").join("settings.json");
        let opencode = temp
            .path()
            .join(".config")
            .join("opencode")
            .join("opencode.json");
        let codex = temp.path().join(".codex").join("config.toml");
        for p in [&gemini, &opencode, &codex] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"\xff\xfe keep me").unwrap();
        }
        for client in ["gemini", "opencode", "codex"] {
            let res = upsert_in_home(
                temp.path(),
                UpsertMcpServerInput {
                    client: client.to_string(),
                    name: "fs".to_string(),
                    command: "npx".to_string(),
                    args: vec![],
                    env: vec![],
                },
            );
            assert!(res.is_err(), "{client}: unreadable config must abort");
        }
        for p in [&gemini, &opencode, &codex] {
            assert_eq!(fs::read(p).unwrap(), b"\xff\xfe keep me");
        }
    }

    fn input_named(client: &str, name: &str) -> UpsertMcpServerInput {
        UpsertMcpServerInput {
            client: client.to_string(),
            name: name.to_string(),
            command: "/bin/echo".to_string(),
            args: vec![],
            env: vec![],
        }
    }

    /// 回归:名字里的空格 / `#` / 引号 / 换行会写出非法的 `[mcp_servers.<name>]`
    /// header,`#` 还会让 header_matches 截断后匹配到别的段造成重复段。
    /// 裸 key 限制只针对 Codex TOML。
    #[test]
    fn upsert_rejects_names_that_break_toml_headers() {
        let temp = tempfile::tempdir().unwrap();
        let too_long = "x".repeat(65);
        for bad in [
            "my server",
            "a#b",
            "a\"b",
            "a\nb",
            "a/b",
            "a.b",
            "@scope/pkg",
            too_long.as_str(),
        ] {
            let err = upsert_in_home(temp.path(), input_named("codex", bad)).unwrap_err();
            assert_eq!(err.code, "VALIDATION_ERROR", "codex accepted {bad:?}");
        }
        assert!(!temp.path().join(".codex").join("config.toml").exists());

        let max = "a".repeat(64);
        for good in ["node_repl", "fs-1", "A9", max.as_str()] {
            upsert_in_home(temp.path(), input_named("codex", good)).unwrap();
        }
    }

    /// JSON 客户端的 key 可以是任意字符串:已有的 `my.server` / `@scope/pkg` /
    /// 含空格的名字必须能编辑;只拒绝空名与控制字符(换行等)。
    #[test]
    fn json_clients_accept_nonbare_names_but_reject_empty_and_control_chars() {
        let temp = tempfile::tempdir().unwrap();
        for client in ["claude_code", "gemini", "opencode"] {
            for good in ["my.server", "my server", "@scope/pkg"] {
                let written = upsert_in_home(temp.path(), input_named(client, good))
                    .unwrap_or_else(|e| panic!("{client} rejected {good:?}: {}", e.message));
                assert_eq!(written.name, good);
            }
            for bad in ["", "  ", "a\nb", "a\tb", "a\u{7f}b"] {
                let err = upsert_in_home(temp.path(), input_named(client, bad)).unwrap_err();
                assert_eq!(err.code, "VALIDATION_ERROR", "{client} accepted {bad:?}");
            }
        }
    }

    #[test]
    fn sync_json_server_with_dotted_name_between_json_clients() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(".claude.json"),
            r#"{"mcpServers":{"my.server":{"command":"/bin/echo"}}}"#,
        )
        .unwrap();
        let out = sync_in_home(
            temp.path(),
            SyncMcpServerInput {
                from_client: "claude_code".into(),
                name: "my.server".into(),
                to_clients: vec!["gemini".into()],
            },
        )
        .unwrap();
        assert_eq!(out[0].id, "gemini:my.server");
    }

    /// 同步到多个客户端时,任何一个目标校验不过就一个都不写。
    #[test]
    fn sync_validates_all_targets_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(".claude.json"),
            r#"{"mcpServers":{"my.server":{"command":"/bin/echo"}}}"#,
        )
        .unwrap();
        let err = sync_in_home(
            temp.path(),
            SyncMcpServerInput {
                from_client: "claude_code".into(),
                name: "my.server".into(),
                to_clients: vec!["gemini".into(), "codex".into()],
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
        assert!(!temp.path().join(".gemini").join("settings.json").exists());
        assert!(!temp.path().join(".codex").join("config.toml").exists());
    }

    /// import 先校验全部条目,任何一条不合法就什么都不写(不能写一半)。
    #[test]
    fn import_validates_all_entries_before_writing_anything() {
        let temp = tempfile::tempdir().unwrap();
        let entry = |name: &str| McpExportServer {
            name: name.to_string(),
            command: "/bin/echo".to_string(),
            args: vec![],
            env: vec![],
            clients: vec!["claude_code".to_string(), "codex".to_string()],
            ..Default::default()
        };
        let payload = serde_json::to_string(&McpExport {
            version: 1,
            servers: vec![entry("good_one"), entry("bad.name")],
        })
        .unwrap();
        let err = import_in_home(temp.path(), &payload, vec![]).unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
        assert!(!temp.path().join(".claude.json").exists());
        assert!(!temp.path().join(".codex").join("config.toml").exists());

        let payload = serde_json::to_string(&McpExport {
            version: 1,
            servers: vec![entry("good_one"), entry("")],
        })
        .unwrap();
        assert!(import_in_home(temp.path(), &payload, vec!["claude_code".into()]).is_err());
        assert!(!temp.path().join(".claude.json").exists());
    }

    #[test]
    fn listing_still_reads_existing_nonconforming_names() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(".claude.json"),
            r#"{"mcpServers":{"my server":{"command":"/bin/echo"}}}"#,
        )
        .unwrap();
        let listed = list_all_from_home(temp.path());
        assert!(listed.iter().any(|s| s.name == "my server"));
        assert!(delete_in_home(temp.path(), "claude_code", "my server").unwrap());
    }

    #[test]
    fn parses_codex_toml_mcp_block() {
        let toml = r#"
model_provider = "OpenAI"

[mcp_servers.node_repl]
command = "/path/node_repl"
args = ["--port", "1234"]

[mcp_servers.node_repl.env]
TOKEN = "secret"
PATH_HINT = "/x"
"#;
        let doc = toml.parse::<toml_edit::DocumentMut>().unwrap();
        let servers = doc.get("mcp_servers").and_then(|v| v.as_table()).unwrap();
        let (name, val) = servers.iter().next().unwrap();
        let tbl = val.as_table().unwrap();
        assert_eq!(name, "node_repl");
        assert_eq!(
            tbl.get("command").and_then(|v| v.as_str()),
            Some("/path/node_repl")
        );
        let env: Vec<String> = tbl
            .get("env")
            .and_then(|v| v.as_table())
            .map(|e| e.iter().map(|(k, _)| k.to_string()).collect())
            .unwrap_or_default();
        // env 只取 key,不含 "secret" 这个 value
        assert!(env.contains(&"TOKEN".to_string()));
        assert!(!env.iter().any(|k| k == "secret"));
    }

    #[test]
    fn parses_claude_json_mcp_block() {
        let json = serde_json::json!({
            "mcpServers": {
                "pencil": { "command": "/p/mcp", "args": ["--app", "cursor"] }
            }
        });
        let servers = json.get("mcpServers").and_then(|v| v.as_object()).unwrap();
        let (name, val) = servers.iter().next().unwrap();
        assert_eq!(name, "pencil");
        assert_eq!(val.get("command").and_then(|v| v.as_str()), Some("/p/mcp"));
        let args: Vec<String> = val
            .get("args")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(args, vec!["--app", "cursor"]);
    }

    #[test]
    fn list_all_returns_unified_model_without_env_values() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            r#"
[mcp_servers.node_repl]
command = "/bin/echo"
args = ["hello"]

[mcp_servers.node_repl.env]
TOKEN = "secret-token"
PLAIN = "visible-value"
"#,
        )
        .unwrap();
        fs::write(
            temp.path().join(".claude.json"),
            r#"{
  "mcpServers": {
    "pencil": {
      "command": "/bin/echo",
      "args": ["world"],
      "env": { "API_KEY": "secret-key" }
    }
  }
}"#,
        )
        .unwrap();

        let servers = list_all_from_home(temp.path());

        let json = serde_json::to_value(&servers).unwrap();
        let arr = json.as_array().unwrap();
        assert_eq!(arr.len(), 2);

        let codex = arr.iter().find(|s| s["name"] == "node_repl").unwrap();
        assert_eq!(codex["id"], "codex:node_repl");
        assert_eq!(codex["transport"], "stdio");
        assert_eq!(codex["enabled_clients"], serde_json::json!(["codex"]));
        assert_eq!(codex["sources"][0]["client"], "codex");
        assert_eq!(codex["validation"]["status"], "valid");
        assert_eq!(codex["env"][0]["has_value"], true);
        assert!(codex["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == "TOKEN" && e["is_sensitive"] == true));
        assert!(!json.to_string().contains("secret-token"));
        assert!(!json.to_string().contains("visible-value"));

        let claude = arr.iter().find(|s| s["name"] == "pencil").unwrap();
        assert_eq!(claude["id"], "claude_code:pencil");
        assert_eq!(
            claude["enabled_clients"],
            serde_json::json!(["claude_code"])
        );
        assert!(claude["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == "API_KEY" && e["is_sensitive"] == true));
        assert!(!json.to_string().contains("secret-key"));
    }

    #[test]
    fn upsert_and_delete_codex_mcp_server_in_temp_home() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            "model = \"gpt-5\"\n\n[mcp_servers.old]\ncommand = \"old\"\n",
        )
        .unwrap();

        upsert_in_home(
            temp.path(),
            UpsertMcpServerInput {
                client: "codex".to_string(),
                name: "node_repl".to_string(),
                command: "/bin/echo".to_string(),
                args: vec!["hello".to_string()],
                env: vec![McpEnvInput {
                    key: "TOKEN".to_string(),
                    value: "secret-token".to_string(),
                }],
            },
        )
        .unwrap();

        let content = fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(content.contains("model = \"gpt-5\""));
        assert!(content.contains("[mcp_servers.old]"));
        assert!(content.contains("[mcp_servers.node_repl]"));
        assert!(content.contains("command = \"/bin/echo\""));
        assert!(content.contains("args = [\"hello\"]"));
        assert!(content.contains("[mcp_servers.node_repl.env]"));
        assert!(content.contains("TOKEN = \"secret-token\""));

        let listed = serde_json::to_string(&list_all_from_home(temp.path())).unwrap();
        assert!(listed.contains("node_repl"));
        assert!(!listed.contains("secret-token"));

        delete_in_home(temp.path(), "codex", "node_repl").unwrap();
        let after = fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(!after.contains("[mcp_servers.node_repl]"));
        assert!(!after.contains("[mcp_servers.node_repl.env]"));
        assert!(after.contains("[mcp_servers.old]"));
    }

    #[test]
    fn rename_codex_mcp_server_is_atomic_and_preserves_env_and_siblings() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            "model = \"gpt-5\"\n\n[mcp_servers.old]\ncommand = \"old-bin\"\nargs = [\"a\"]\n\n[mcp_servers.old.env]\nTOKEN = \"secret-token\"\n\n[mcp_servers.sibling]\ncommand = \"keep\"\n",
        )
        .unwrap();
        let renamed = rename_in_home(
            temp.path(),
            RenameMcpServerInput {
                client: "codex".into(),
                old_name: "old".into(),
                name: "fresh".into(),
                command: "new-bin".into(),
                args: vec!["b".into()],
                env: vec![McpEnvInput {
                    key: "TOKEN".into(),
                    value: String::new(),
                }],
            },
        )
        .unwrap();
        assert_eq!(renamed.name, "fresh");
        let content = fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(!content.contains("[mcp_servers.old]"));
        assert!(content.contains("[mcp_servers.fresh]"));
        assert!(content.contains("TOKEN = \"secret-token\""));
        assert!(content.contains("[mcp_servers.sibling]"));
    }

    #[test]
    fn rename_conflict_rejects_without_touching_config() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(".claude.json"),
            r#"{"mcpServers":{"old":{"command":"old"},"taken":{"command":"keep","env":{"TOKEN":"value"}}}}"#,
        )
        .unwrap();
        let before = fs::read(temp.path().join(".claude.json")).unwrap();
        let err = rename_in_home(
            temp.path(),
            RenameMcpServerInput {
                client: "claude_code".into(),
                old_name: "old".into(),
                name: "taken".into(),
                command: "new".into(),
                args: vec![],
                env: vec![],
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
        assert_eq!(fs::read(temp.path().join(".claude.json")).unwrap(), before);
    }

    #[test]
    fn upsert_and_delete_claude_mcp_server_in_temp_home() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join(".claude.json"),
            r#"{"theme":"dark","mcpServers":{"old":{"command":"old"}}}"#,
        )
        .unwrap();

        upsert_in_home(
            temp.path(),
            UpsertMcpServerInput {
                client: "claude_code".to_string(),
                name: "pencil".to_string(),
                command: "/bin/echo".to_string(),
                args: vec!["world".to_string()],
                env: vec![McpEnvInput {
                    key: "API_KEY".to_string(),
                    value: "secret-key".to_string(),
                }],
            },
        )
        .unwrap();

        let content = fs::read_to_string(temp.path().join(".claude.json")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(json["theme"], "dark");
        assert_eq!(json["mcpServers"]["old"]["command"], "old");
        assert_eq!(json["mcpServers"]["pencil"]["command"], "/bin/echo");
        assert_eq!(
            json["mcpServers"]["pencil"]["args"],
            serde_json::json!(["world"])
        );
        assert_eq!(json["mcpServers"]["pencil"]["env"]["API_KEY"], "secret-key");

        let listed = serde_json::to_string(&list_all_from_home(temp.path())).unwrap();
        assert!(listed.contains("pencil"));
        assert!(!listed.contains("secret-key"));

        delete_in_home(temp.path(), "claude_code", "pencil").unwrap();
        let after: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(temp.path().join(".claude.json")).unwrap())
                .unwrap();
        assert!(after["mcpServers"].get("pencil").is_none());
        assert_eq!(after["mcpServers"]["old"]["command"], "old");
    }

    #[test]
    fn upsert_preserves_existing_env_value_when_input_value_is_blank() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            r#"
[mcp_servers.node_repl]
command = "/bin/echo"
args = ["old"]

[mcp_servers.node_repl.env]
TOKEN = "secret-token"
"#,
        )
        .unwrap();

        upsert_in_home(
            temp.path(),
            UpsertMcpServerInput {
                client: "codex".to_string(),
                name: "node_repl".to_string(),
                command: "/bin/echo".to_string(),
                args: vec!["new".to_string()],
                env: vec![McpEnvInput {
                    key: "TOKEN".to_string(),
                    value: "".to_string(),
                }],
            },
        )
        .unwrap();

        let content = fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(content.contains("args = [\"new\"]"));
        assert!(content.contains("TOKEN = \"secret-token\""));
    }

    #[test]
    fn sync_copies_codex_server_to_claude_with_env_value_hidden_from_list() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            r#"
[mcp_servers.node_repl]
command = "/bin/echo"
args = ["hello"]

[mcp_servers.node_repl.env]
TOKEN = "secret-token"
"#,
        )
        .unwrap();

        let synced = sync_in_home(
            temp.path(),
            SyncMcpServerInput {
                from_client: "codex".to_string(),
                name: "node_repl".to_string(),
                to_clients: vec!["claude_code".to_string()],
            },
        )
        .unwrap();

        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].id, "claude_code:node_repl");

        let claude_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(temp.path().join(".claude.json")).unwrap())
                .unwrap();
        assert_eq!(
            claude_json["mcpServers"]["node_repl"]["command"],
            "/bin/echo"
        );
        assert_eq!(
            claude_json["mcpServers"]["node_repl"]["args"],
            serde_json::json!(["hello"])
        );
        assert_eq!(
            claude_json["mcpServers"]["node_repl"]["env"]["TOKEN"],
            "secret-token"
        );

        let listed = serde_json::to_string(&list_all_from_home(temp.path())).unwrap();
        assert!(listed.contains("claude_code:node_repl"));
        assert!(!listed.contains("secret-token"));
    }

    #[test]
    fn invalid_client_configs_are_reported_as_validation_entries() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(codex_dir.join("config.toml"), "[mcp_servers.bad\n").unwrap();
        fs::write(temp.path().join(".claude.json"), "{ bad json").unwrap();

        let servers = list_all_from_home(temp.path());
        assert_eq!(servers.len(), 2);
        assert!(servers.iter().any(|s| {
            s.id == "codex:__config__"
                && s.validation.status == "invalid"
                && s.validation
                    .issues
                    .iter()
                    .any(|i| i.code == "client_config_invalid")
        }));
        assert!(servers.iter().any(|s| {
            s.id == "claude_code:__config__"
                && s.validation.status == "invalid"
                && s.validation
                    .issues
                    .iter()
                    .any(|i| i.code == "client_config_invalid")
        }));
    }

    #[test]
    fn export_hides_secret_values_by_default_and_can_include_them() {
        let temp = tempfile::tempdir().unwrap();
        let codex_dir = temp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            r#"
[mcp_servers.node_repl]
command = "/bin/echo"
args = ["hello"]

[mcp_servers.node_repl.env]
TOKEN = "secret-token"
"#,
        )
        .unwrap();

        let safe = export_from_home(temp.path(), false).unwrap();
        assert!(safe.contains("node_repl"));
        assert!(!safe.contains("secret-token"));
        let safe_json: McpExport = serde_json::from_str(&safe).unwrap();
        assert_eq!(safe_json.servers[0].env[0].value, None);
        assert!(safe_json.servers[0].env[0].has_value);

        let with_secrets = export_from_home(temp.path(), true).unwrap();
        assert!(with_secrets.contains("secret-token"));
        let secret_json: McpExport = serde_json::from_str(&with_secrets).unwrap();
        assert_eq!(
            secret_json.servers[0].env[0].value.as_deref(),
            Some("secret-token")
        );
    }

    #[test]
    fn import_writes_payload_to_selected_clients() {
        let temp = tempfile::tempdir().unwrap();
        let payload = serde_json::to_string(&McpExport {
            version: 1,
            servers: vec![McpExportServer {
                name: "node_repl".to_string(),
                command: "/bin/echo".to_string(),
                args: vec!["hello".to_string()],
                env: vec![McpExportEnv {
                    key: "TOKEN".to_string(),
                    value: Some("secret-token".to_string()),
                    has_value: true,
                    is_sensitive: true,
                }],
                clients: vec!["codex".to_string()],
                ..Default::default()
            }],
        })
        .unwrap();

        let imported =
            import_in_home(temp.path(), &payload, vec!["claude_code".to_string()]).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].id, "claude_code:node_repl");
        let claude_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(temp.path().join(".claude.json")).unwrap())
                .unwrap();
        assert_eq!(
            claude_json["mcpServers"]["node_repl"]["env"]["TOKEN"],
            "secret-token"
        );
    }

    #[test]
    fn upsert_and_list_gemini_and_opencode_mcp() {
        let temp = tempfile::tempdir().unwrap();
        upsert_in_home(
            temp.path(),
            UpsertMcpServerInput {
                client: "gemini".to_string(),
                name: "github".to_string(),
                command: "npx".to_string(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                env: vec![],
            },
        )
        .unwrap();
        upsert_in_home(
            temp.path(),
            UpsertMcpServerInput {
                client: "opencode".to_string(),
                name: "fs".to_string(),
                command: "npx".to_string(),
                args: vec!["-y".into(), "mcp-filesystem".into()],
                env: vec![],
            },
        )
        .unwrap();
        let listed = list_all_from_home(temp.path());
        assert!(listed.iter().any(|s| s.id == "gemini:github"));
        assert!(listed.iter().any(|s| s.id == "opencode:fs"));
        let oc: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(
                temp.path()
                    .join(".config")
                    .join("opencode")
                    .join("opencode.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(oc["mcp"]["fs"]["type"], "local");
        assert_eq!(
            oc["mcp"]["fs"]["command"],
            serde_json::json!(["npx", "-y", "mcp-filesystem"])
        );
        let gemini: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(temp.path().join(".gemini").join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(gemini["mcpServers"]["github"]["command"], "npx");
    }

    // ── R8:同名不同配置、编辑丢字段、导入清空密钥 ──

    fn write_file(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read_json_file(path: &Path) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    /// 旧实现把 url 型 server 当成「缺 command」的 stdio。
    #[test]
    fn remote_servers_are_listed_with_their_real_transport() {
        let temp = tempfile::tempdir().unwrap();
        write_file(
            &temp.path().join(".claude.json"),
            r#"{"mcpServers":{"docs":{"type":"http","url":"https://mcp.example.com/mcp"}}}"#,
        );
        write_file(
            &temp.path().join(".codex/config.toml"),
            "[mcp_servers.docs]\nurl = \"https://mcp.example.com/mcp\"\n",
        );
        for server in list_all_from_home(temp.path()) {
            let view = serde_json::to_value(&server).unwrap();
            assert_eq!(view["transport"], "http", "{}", server.id);
            assert_eq!(server.validation.status, "valid", "{}", server.id);
        }
    }

    /// 旧实现用只含 command/args/env 的新条目整体替换,其余字段全部丢失。
    #[test]
    fn editing_keeps_fields_the_form_does_not_know_about() {
        let temp = tempfile::tempdir().unwrap();
        let claude = temp.path().join(".claude.json");
        write_file(
            &claude,
            r#"{"mcpServers":{"fs":{"command":"/bin/echo","args":["a"],"timeout":5000,"disabled":true}}}"#,
        );
        let mut edit = input_named("claude_code", "fs");
        edit.args = vec!["b".into()];
        upsert_in_home(temp.path(), edit).unwrap();
        let entry = read_json_file(&claude)["mcpServers"]["fs"].clone();
        assert_eq!(entry["args"], serde_json::json!(["b"]));
        assert_eq!(entry["timeout"], 5000);
        assert_eq!(entry["disabled"], true);

        let codex = temp.path().join(".codex/config.toml");
        write_file(
            &codex,
            "# mine\n[mcp_servers.fs]\ncommand = \"/bin/echo\"\nenv = { TOKEN = \"secret\" }\nstartup_timeout_sec = 30\nenabled = false\n",
        );
        let mut edit = input_named("codex", "fs");
        edit.env = vec![McpEnvInput {
            key: "TOKEN".into(),
            value: String::new(),
        }];
        upsert_in_home(temp.path(), edit).unwrap();
        let text = fs::read_to_string(&codex).unwrap();
        let doc = text.parse::<toml_edit::DocumentMut>().expect(&text);
        let entry = &doc["mcp_servers"]["fs"];
        assert_eq!(entry["startup_timeout_sec"].as_integer(), Some(30));
        assert_eq!(entry["enabled"].as_bool(), Some(false));
        assert_eq!(entry["env"]["TOKEN"].as_str(), Some("secret"), "{text}");
        assert!(text.starts_with("# mine"));
    }

    /// 默认导出不含密钥;导回同名 server 时旧实现清空原有 env。
    #[test]
    fn importing_a_secretless_export_keeps_existing_env_values() {
        let temp = tempfile::tempdir().unwrap();
        let claude = temp.path().join(".claude.json");
        write_file(
            &claude,
            r#"{"mcpServers":{"fs":{"command":"/bin/echo","args":[],"env":{"TOKEN":"secret"}}}}"#,
        );
        let payload = export_from_home(temp.path(), false).unwrap();
        import_in_home(temp.path(), &payload, vec!["claude_code".into()]).unwrap();
        assert_eq!(
            read_json_file(&claude)["mcpServers"]["fs"]["env"]["TOKEN"],
            "secret"
        );
    }

    /// 旧实现只删 `[mcp_servers.x]` 与 `.env`,别的子表留下来又拼出一个残缺的 x。
    #[test]
    fn deleting_a_codex_server_removes_all_of_its_subtables() {
        let temp = tempfile::tempdir().unwrap();
        let codex = temp.path().join(".codex/config.toml");
        write_file(
            &codex,
            "[mcp_servers.x]\nurl = \"https://mcp.example.com\"\n\n[mcp_servers.x.http_headers]\nX-Team = \"a\"\n\n[mcp_servers.keep]\ncommand = \"/bin/echo\"\n",
        );
        assert!(delete_in_home(temp.path(), "codex", "x").unwrap());
        let text = fs::read_to_string(&codex).unwrap();
        let doc = text.parse::<toml_edit::DocumentMut>().unwrap();
        assert!(doc["mcp_servers"].get("x").is_none(), "{text}");
        assert!(doc["mcp_servers"].get("keep").is_some());
    }

    /// 列表里被脱敏的值原样提交回来时,文件里必须还是原密钥,不能写进星号。
    #[test]
    fn masked_placeholders_never_overwrite_the_stored_secret() {
        let temp = tempfile::tempdir().unwrap();
        let claude = temp.path().join(".claude.json");
        write_file(
            &claude,
            r#"{"mcpServers":{"fs":{"command":"/bin/echo","args":[],"env":{"TOKEN":"secret-value-123"}}}}"#,
        );
        for placeholder in ["••••••••-123", "********", "secr****-123"] {
            let mut edit = input_named("claude_code", "fs");
            edit.env = vec![McpEnvInput {
                key: "TOKEN".into(),
                value: placeholder.into(),
            }];
            upsert_in_home(temp.path(), edit).unwrap();
            assert_eq!(
                read_json_file(&claude)["mcpServers"]["fs"]["env"]["TOKEN"],
                "secret-value-123",
                "placeholder {placeholder}"
            );
        }
        let before = fs::read(&claude).unwrap();
        let mut edit = input_named("claude_code", "fs");
        edit.env = vec![McpEnvInput {
            key: "BRAND_NEW".into(),
            value: "••••••••".into(),
        }];
        assert!(upsert_in_home(temp.path(), edit).is_err());
        assert_eq!(fs::read(&claude).unwrap(), before);
    }
}
