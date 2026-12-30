//! 宿主（调用方）一键接入：复用现有 `tools::mcp_store`（MCP 配置读写）与
//! `tools::skills` 的目录约定，为 Claude Code / Codex / Pi / OpenCode / Gemini /
//! Kimi 等宿主写入 `muxlayer` MCP 入口并安装通用 `agent-delegate` Skill。
//!
//! 安全/数据保护：
//! - 只修改 MuxLayer 自己管理的条目（`muxlayer` MCP server / `agent-delegate` 目录）；
//! - 写入前读取最新内容、记录指纹、备份原文件（0600）、原子替换并写后重新解析；
//! - 幂等：已满足要求返回 ALREADY_CONFIGURED 等价结果，不产生重复条目/备份；
//! - 用户手动修改过的 MCP 条目或 Skill 文件不会被静默覆盖，需要显式 repair；
//! - 移除只删我们自己管理且未被修改的内容，保留其它 MCP server/Skill/配置。
//!
//! 本模块只在 desktop feature 下编译（依赖 tools 模块）。
use crate::agent_gateway::discovery;
use crate::agent_gateway::manifest::DiscoveryRules;
use crate::errors::{codes, AppError};
use crate::fsutil;
use crate::tools::client_registry::ClientId;
use crate::tools::mcp_store::{self, McpConfigFile, McpScope, McpTransport, ServerConfig};
use crate::tools::skills;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::process::Command as TokioCommand;

pub const MCP_SERVER_NAME: &str = "muxlayer";
pub const SKILL_ID: &str = "agent-delegate";
pub const SKILL_VERSION: &str = "1.1.0";

const SKILL_MD: &str = include_str!("../resources/agent-delegate/SKILL.md");
const REF_CAPABILITIES: &str =
    include_str!("../resources/agent-delegate/references/capabilities.md");
const REF_DELEGATION: &str = include_str!("../resources/agent-delegate/references/delegation.md");
const REF_SESSIONS: &str = include_str!("../resources/agent-delegate/references/sessions.md");
const REF_PERMISSIONS: &str = include_str!("../resources/agent-delegate/references/permissions.md");
const REF_VERIFICATION: &str =
    include_str!("../resources/agent-delegate/references/verification.md");
const REF_RECOVERY: &str = include_str!("../resources/agent-delegate/references/recovery.md");

fn skill_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("SKILL.md", SKILL_MD),
        ("references/capabilities.md", REF_CAPABILITIES),
        ("references/delegation.md", REF_DELEGATION),
        ("references/sessions.md", REF_SESSIONS),
        ("references/permissions.md", REF_PERMISSIONS),
        ("references/verification.md", REF_VERIFICATION),
        ("references/recovery.md", REF_RECOVERY),
    ]
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn normalize(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
pub struct HostIntegrationStatus {
    pub host_id: String,
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub executable: Option<String>,
    /// mcp+skill | mcp_only | cli_only | unsupported
    pub integration_mode: String,
    /// configured | not_configured | stale | conflict | error | unsupported
    pub mcp_state: String,
    /// installed | update_available | not_installed | modified | unsupported
    pub skill_state: String,
    pub skill_version: Option<String>,
    pub ready: bool,
    /// not_configured | partially_configured | configured | reload_required |
    /// verified | broken
    pub verification_state: String,
    pub verification_detail: Option<String>,
    pub mcp_tools_verified: bool,
    pub skill_loadable: Option<bool>,
    pub config_path: Option<String>,
    pub skill_path: Option<String>,
    pub requires_reload: bool,
    pub can_setup: bool,
    pub can_remove: bool,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
pub struct HostSetupOutcome {
    pub host_id: String,
    /// configured | already_configured | updated | repaired | removed | already_removed | partial
    pub action: String,
    pub mcp_state: String,
    pub skill_state: String,
    pub mcp_changed: bool,
    pub skill_changed: bool,
    pub skill_version: Option<String>,
    pub skill_trusted: bool,
    pub verification_state: String,
    pub verification_detail: Option<String>,
    pub mcp_tools_verified: bool,
    pub skill_loadable: Option<bool>,
    pub backup_paths: Vec<String>,
    pub warnings: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
pub struct HostVerification {
    pub host_id: String,
    pub config_valid: bool,
    pub mcp_configured: bool,
    pub gateway_entry_matches: bool,
    pub skill_installed: bool,
    pub skill_matches_release: bool,
    pub mcp_tools_verified: bool,
    pub skill_loadable: Option<bool>,
    pub verification_state: String,
    pub ok: bool,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ManagedHost {
    #[serde(default)]
    mcp_command: Option<String>,
    #[serde(default)]
    mcp_args: Option<Vec<String>>,
    #[serde(default)]
    skill_version: Option<String>,
    #[serde(default)]
    skill_files: BTreeMap<String, String>,
    #[serde(default)]
    skill_dir: Option<String>,
    #[serde(default)]
    verification_ok: bool,
    #[serde(default)]
    verification_state: Option<String>,
    #[serde(default)]
    verification_detail: Option<String>,
    #[serde(default)]
    mcp_tools_verified: bool,
    #[serde(default)]
    skill_loadable: Option<bool>,
    #[serde(default)]
    verified_at: Option<String>,
    #[serde(default)]
    updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ManagedState {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    hosts: BTreeMap<String, ManagedHost>,
}

enum HostMcp {
    Store(ClientId),
    Json(PathBuf),
    /// TOML with `[[mcp_servers]]` array-of-tables (CodeLeveler).
    Toml(PathBuf),
    Unsupported,
}

struct HostSpec {
    id: &'static str,
    name: &'static str,
    skill_source: Option<&'static str>,
    mcp: HostMcp,
    bin: &'static str,
    version_args: &'static [&'static str],
    version_pattern: Option<&'static str>,
    env_override: &'static str,
    mode: &'static str,
    /// Environment variable that redirects this host's own config root
    /// (CodeLeveler: `LEVELER_HOME`). `None` means the root is `$HOME`.
    home_env: Option<&'static str>,
    /// Fallback config-root subdirectory under `$HOME` when `home_env` is unset.
    default_root_subdir: Option<&'static str>,
    /// Install the packaged skill under `<host_root>/skills/<id>` instead of
    /// the shared per-host skill roots.
    skill_dir_in_root: bool,
    /// Static prefix for the host CLI's per-definition trust approval
    /// (CodeLeveler: `trust allow --definition <path> --yes`).
    skill_trust_args: Option<&'static [&'static str]>,
    /// Static prefix for revoking a per-definition trust record.
    skill_trust_revoke_args: Option<&'static [&'static str]>,
    /// Static argv for a live structured skill-registry probe (JSON output).
    skill_probe_args: Option<&'static [&'static str]>,
}

fn hosts() -> Vec<HostSpec> {
    vec![
        HostSpec {
            id: "claude-code",
            name: "Claude Code",
            skill_source: Some("claude"),
            mcp: HostMcp::Store(ClientId::ClaudeCode),
            bin: "claude",
            version_args: &["--version"],
            version_pattern: Some(r"([0-9]+\.[0-9]+\.[0-9]+) \(Claude Code\)"),
            env_override: "AGENTGATE_CLAUDE_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "mcp+skill",
        },
        HostSpec {
            id: "codex",
            name: "Codex",
            skill_source: Some("codex"),
            mcp: HostMcp::Store(ClientId::Codex),
            bin: "codex",
            version_args: &["--version"],
            version_pattern: Some(r"codex-cli\s+([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_CODEX_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "mcp+skill",
        },
        HostSpec {
            id: "pi",
            name: "Pi",
            skill_source: Some("pi"),
            mcp: HostMcp::Json(PathBuf::from(".pi/agent/mcp.json")),
            bin: "pi",
            version_args: &["--version"],
            version_pattern: Some(r"([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_PI_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "mcp+skill",
        },
        HostSpec {
            id: "opencode",
            name: "OpenCode",
            skill_source: Some("opencode"),
            mcp: HostMcp::Store(ClientId::OpenCode),
            bin: "opencode",
            version_args: &["--version"],
            version_pattern: Some(r"([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_OPENCODE_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "mcp+skill",
        },
        HostSpec {
            id: "gemini-cli",
            name: "Gemini CLI",
            skill_source: Some("gemini"),
            mcp: HostMcp::Store(ClientId::Gemini),
            bin: "gemini",
            version_args: &["--version"],
            version_pattern: Some(r"([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_GEMINI_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "mcp+skill",
        },
        HostSpec {
            id: "kimi-code",
            name: "Kimi Code",
            skill_source: None,
            mcp: HostMcp::Json(PathBuf::from(".kimi-code/mcp.json")),
            bin: "kimi",
            version_args: &["--version"],
            version_pattern: Some(r"([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_KIMI_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "mcp_only",
        },
        HostSpec {
            id: "grok-build",
            name: "Grok Build",
            skill_source: None,
            mcp: HostMcp::Unsupported,
            bin: "grok",
            version_args: &["--version"],
            version_pattern: Some(r"grok\s+([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_GROK_BIN",
            home_env: None,
            default_root_subdir: None,
            skill_dir_in_root: false,
            skill_trust_args: None,
            skill_trust_revoke_args: None,
            skill_probe_args: None,
            mode: "cli_only",
        },
        HostSpec {
            id: "codeleveler",
            name: "CodeLeveler",
            skill_source: Some("leveler"),
            mcp: HostMcp::Toml(PathBuf::from("config.toml")),
            bin: "leveler",
            version_args: &["--version"],
            version_pattern: Some(r"([0-9]+\.[0-9]+\.[0-9]+)"),
            env_override: "AGENTGATE_LEVELER_BIN",
            home_env: Some("LEVELER_HOME"),
            default_root_subdir: Some(".leveler"),
            skill_dir_in_root: true,
            skill_trust_args: Some(&["trust", "allow", "--definition"]),
            skill_trust_revoke_args: Some(&["trust", "revoke-definition"]),
            skill_probe_args: Some(&["skills", "list", "--json"]),
            mode: "mcp+skill",
        },
    ]
}

fn spec(host_id: &str) -> Result<HostSpec, AppError> {
    hosts()
        .into_iter()
        .find(|h| h.id == host_id)
        .ok_or_else(|| {
            AppError::new(
                codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
                format!("unknown host integration: {host_id}"),
            )
        })
}

/// Config root for a host: `$LEVELER_HOME` when set for CodeLeveler, else
/// `<home>/.leveler`; every other host root is `<home>`.
fn host_root(home: &Path, spec: &HostSpec) -> PathBuf {
    match spec.home_env {
        Some(var) => std::env::var_os(var)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                spec.default_root_subdir
                    .map(|sub| home.join(sub))
                    .unwrap_or_else(|| home.to_path_buf())
            }),
        None => home.to_path_buf(),
    }
}

fn host_mcp_path(home: &Path, spec: &HostSpec) -> Option<PathBuf> {
    match &spec.mcp {
        HostMcp::Store(client) => Some(mcp_store::config_path(home, *client)),
        HostMcp::Json(rel) | HostMcp::Toml(rel) => Some(host_root(home, spec).join(rel)),
        HostMcp::Unsupported => None,
    }
}

fn managed_path(data_dir: &Path) -> PathBuf {
    data_dir.join("host-integrations.json")
}

fn backups_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("host-integrations-backups")
}

fn load_managed(data_dir: &Path) -> ManagedState {
    let Ok(raw) = std::fs::read_to_string(managed_path(data_dir)) else {
        return ManagedState {
            schema: 1,
            hosts: BTreeMap::new(),
        };
    };
    serde_json::from_str::<ManagedState>(&raw).unwrap_or_else(|_| ManagedState {
        schema: 1,
        hosts: BTreeMap::new(),
    })
}

fn save_managed(data_dir: &Path, state: &ManagedState) -> Result<(), AppError> {
    let dir = data_dir;
    std::fs::create_dir_all(dir).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create data dir: {e}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| AppError::internal(e.to_string()))?;
    fsutil::atomic_write(&managed_path(data_dir), &bytes, Some(0o600)).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot save host integration state: {e}"),
        )
    })
}

fn backup_bytes(
    data_dir: &Path,
    host_id: &str,
    suffix: &str,
    bytes: &[u8],
) -> Result<PathBuf, AppError> {
    let dir = backups_dir(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create backup dir: {e}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let path = dir.join(format!(
        "{host_id}-{suffix}-{stamp}-{}.bak",
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    let mut file = options.open(&path).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create backup file: {e}"),
        )
    })?;
    file.write_all(bytes).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot write backup file: {e}"),
        )
    })?;
    file.sync_all().ok();
    prune_backups(data_dir, host_id);
    Ok(path)
}

fn prune_backups(data_dir: &Path, host_id: &str) {
    let dir = backups_dir(data_dir);
    let prefix = format!("{host_id}-");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, e.path()))
        })
        .collect();
    files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, path) in files.into_iter().skip(10) {
        let _ = std::fs::remove_file(path);
    }
}

fn desired_server(serve: &Path) -> ServerConfig {
    ServerConfig {
        transport: McpTransport::Stdio,
        command: serve.to_string_lossy().to_string(),
        args: vec!["mcp-agent".into()],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        env: BTreeMap::new(),
        is_enabled: true,
        extra_fields: Vec::new(),
    }
}

enum McpFile {
    Store(McpConfigFile),
    Json {
        path: PathBuf,
        original: Option<Vec<u8>>,
        value: serde_json::Value,
        parse_error: Option<String>,
    },
    Toml {
        path: PathBuf,
        original: Option<Vec<u8>>,
        doc: toml_edit::DocumentMut,
        parse_error: Option<String>,
    },
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(AppError::new(
            codes::AGENT_GATEWAY_MCP_CONFLICT,
            format!("cannot read {}: {e}", path.display()),
        )),
    }
}

fn string_map_from_json(value: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    value
        .and_then(|v| v.as_object())
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn server_entry_from_json(entry: &serde_json::Value) -> ServerConfig {
    let command = entry
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let args = entry
        .get("args")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let url = entry
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let env = string_map_from_json(entry.get("env"));
    let headers = string_map_from_json(entry.get("headers"));
    let cwd = entry
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let is_enabled = entry
        .get("enabled")
        .or_else(|| entry.get("is_enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let known = [
        "command",
        "args",
        "url",
        "env",
        "headers",
        "cwd",
        "enabled",
        "is_enabled",
        "type",
    ];
    let extra_fields = entry
        .as_object()
        .map(|map| {
            map.keys()
                .filter(|k| !known.contains(&k.as_str()))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    ServerConfig {
        transport: if command.is_empty() {
            McpTransport::Unknown
        } else {
            McpTransport::Stdio
        },
        command,
        args,
        cwd,
        url,
        headers,
        env,
        is_enabled,
        extra_fields,
    }
}

fn server_entry_from_toml(table: &toml_edit::Table) -> ServerConfig {
    let command = table
        .get("command")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    let args = table
        .get("args")
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let map_from = |key: &str| -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(item) = table.get(key) {
            if let Some(t) = item.as_table() {
                for (k, v) in t.iter() {
                    if let Some(s) = v.as_str() {
                        out.insert(k.to_string(), s.to_string());
                    }
                }
            } else if let Some(t) = item.as_inline_table() {
                for (k, v) in t.iter() {
                    if let Some(s) = v.as_str() {
                        out.insert(k.to_string(), s.to_string());
                    }
                }
            }
        }
        out
    };
    let cwd = table
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let url = table
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let env = map_from("env");
    let headers = map_from("headers");
    let is_enabled = table
        .get("enabled")
        .or_else(|| table.get("is_enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let known = [
        "name",
        "command",
        "args",
        "url",
        "env",
        "headers",
        "cwd",
        "enabled",
        "is_enabled",
    ];
    let extra_fields = table
        .iter()
        .map(|(k, _)| k.to_string())
        .filter(|k| !known.contains(&k.as_str()))
        .collect();
    ServerConfig {
        transport: if command.is_empty() {
            McpTransport::Unknown
        } else {
            McpTransport::Stdio
        },
        command,
        args,
        cwd,
        url,
        headers,
        env,
        is_enabled,
        extra_fields,
    }
}

fn codeleveler_tables(doc: &toml_edit::DocumentMut) -> Option<&toml_edit::ArrayOfTables> {
    doc.get("mcp_servers")
        .and_then(|item| item.as_array_of_tables())
}

impl McpFile {
    fn open(home: &Path, spec: &HostSpec) -> Result<Self, AppError> {
        match &spec.mcp {
            HostMcp::Store(client) => Ok(Self::Store(McpConfigFile::open(home, *client)?)),
            HostMcp::Json(rel) => {
                let path = host_root(home, spec).join(rel);
                let original = read_optional(&path)?;
                let (value, parse_error) = match &original {
                    Some(bytes) => match serde_json::from_slice::<serde_json::Value>(bytes) {
                        Ok(value) if value.is_object() => (value, None),
                        Ok(_) => (
                            serde_json::Value::Object(serde_json::Map::new()),
                            Some("top level must be a JSON object".to_string()),
                        ),
                        Err(e) => (
                            serde_json::Value::Object(serde_json::Map::new()),
                            Some(e.to_string()),
                        ),
                    },
                    None => (serde_json::Value::Object(serde_json::Map::new()), None),
                };
                Ok(Self::Json {
                    path,
                    original,
                    value,
                    parse_error,
                })
            }
            HostMcp::Toml(rel) => {
                let path = host_root(home, spec).join(rel);
                let original = read_optional(&path)?;
                let (doc, parse_error) = match &original {
                    Some(bytes) => match std::str::from_utf8(bytes) {
                        Ok(text) => match text.parse::<toml_edit::DocumentMut>() {
                            Ok(doc) => (doc, None),
                            Err(e) => (toml_edit::DocumentMut::new(), Some(e.to_string())),
                        },
                        Err(e) => (toml_edit::DocumentMut::new(), Some(e.to_string())),
                    },
                    None => (toml_edit::DocumentMut::new(), None),
                };
                Ok(Self::Toml {
                    path,
                    original,
                    doc,
                    parse_error,
                })
            }
            HostMcp::Unsupported => Err(AppError::validation(format!(
                "{} does not have a verified MCP configuration layout in this release",
                spec.name
            ))),
        }
    }

    fn path(&self) -> PathBuf {
        match self {
            Self::Store(file) => file.path.clone(),
            Self::Json { path, .. } | Self::Toml { path, .. } => path.clone(),
        }
    }

    fn original_bytes(&self) -> Option<Vec<u8>> {
        match self {
            Self::Store(file) => file.original.as_ref().map(|s| s.as_bytes().to_vec()),
            Self::Json { original, .. } | Self::Toml { original, .. } => original.clone(),
        }
    }

    fn parse_error(&self) -> Option<String> {
        match self {
            Self::Store(_) => None,
            Self::Json { parse_error, .. } | Self::Toml { parse_error, .. } => parse_error.clone(),
        }
    }

    fn entry(&self, name: &str) -> Result<Option<ServerConfig>, AppError> {
        match self {
            Self::Store(file) => file.get(&McpScope::User, name),
            Self::Json { value, .. } => {
                let Some(entry) = value
                    .get("mcpServers")
                    .and_then(|servers| servers.get(name))
                else {
                    return Ok(None);
                };
                Ok(Some(server_entry_from_json(entry)))
            }
            Self::Toml { doc, .. } => {
                for table in codeleveler_tables(doc).into_iter().flatten() {
                    if table.get("name").and_then(|item| item.as_str()) == Some(name) {
                        return Ok(Some(server_entry_from_toml(table)));
                    }
                }
                Ok(None)
            }
        }
    }

    fn set_entry(&mut self, name: &str, desired: &ServerConfig) -> Result<(), AppError> {
        match self {
            Self::Store(file) => file.set(&McpScope::User, name, desired),
            Self::Json { value, .. } => {
                let root = value.as_object_mut().ok_or_else(|| {
                    AppError::new(
                        codes::AGENT_GATEWAY_MCP_CONFLICT,
                        "config root is not an object",
                    )
                })?;
                let servers = root
                    .entry("mcpServers".to_string())
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
                let Some(servers) = servers.as_object_mut() else {
                    return Err(AppError::new(
                        codes::AGENT_GATEWAY_MCP_CONFLICT,
                        "mcpServers is not an object",
                    ));
                };
                let mut entry = serde_json::Map::new();
                entry.insert("command".into(), desired.command.clone().into());
                entry.insert(
                    "args".into(),
                    serde_json::Value::Array(
                        desired
                            .args
                            .iter()
                            .cloned()
                            .map(serde_json::Value::String)
                            .collect(),
                    ),
                );
                servers.insert(name.to_string(), serde_json::Value::Object(entry));
                Ok(())
            }
            Self::Toml { doc, .. } => {
                if let Some(existing) = doc.get("mcp_servers") {
                    if existing.as_array_of_tables().is_none() {
                        return Err(AppError::new(
                            codes::AGENT_GATEWAY_MCP_CONFLICT,
                            "mcp_servers is not an array of tables",
                        ));
                    }
                }
                let mut tables = toml_edit::ArrayOfTables::new();
                for table in codeleveler_tables(doc).into_iter().flatten() {
                    if table.get("name").and_then(|item| item.as_str()) != Some(name) {
                        tables.push(table.clone());
                    }
                }
                let mut table = toml_edit::Table::new();
                table.insert("name", toml_edit::value(name));
                table.insert("command", toml_edit::value(desired.command.clone()));
                let args: toml_edit::Array = desired
                    .args
                    .iter()
                    .map(|arg| toml_edit::Value::from(arg.clone()))
                    .collect();
                table.insert("args", toml_edit::value(args));
                tables.push(table);
                doc.insert("mcp_servers", toml_edit::Item::ArrayOfTables(tables));
                Ok(())
            }
        }
    }

    fn remove_entry(&mut self, name: &str) -> Result<bool, AppError> {
        match self {
            Self::Store(file) => file.remove(&McpScope::User, name),
            Self::Json { value, .. } => {
                let removed = value
                    .get_mut("mcpServers")
                    .and_then(|s| s.as_object_mut())
                    .and_then(|servers| servers.remove(name))
                    .is_some();
                Ok(removed)
            }
            Self::Toml { doc, .. } => {
                let Some(existing) = doc.get("mcp_servers") else {
                    return Ok(false);
                };
                let Some(tables) = existing.as_array_of_tables() else {
                    return Ok(false);
                };
                let mut kept = toml_edit::ArrayOfTables::new();
                let mut removed = false;
                for table in tables {
                    if table.get("name").and_then(|item| item.as_str()) == Some(name) {
                        removed = true;
                    } else {
                        kept.push(table.clone());
                    }
                }
                if removed {
                    doc.insert("mcp_servers", toml_edit::Item::ArrayOfTables(kept));
                }
                Ok(removed)
            }
        }
    }

    fn render(&self) -> Result<String, AppError> {
        match self {
            Self::Store(file) => file.render(),
            Self::Json { value, .. } => serde_json::to_string_pretty(value)
                .map(|text| format!("{text}\n"))
                .map_err(|e| AppError::internal(e.to_string())),
            Self::Toml { doc, .. } => Ok(doc.to_string()),
        }
    }
}

fn entry_matches(entry: &ServerConfig, command: &str, args: &[String]) -> bool {
    entry.transport == McpTransport::Stdio
        && entry.is_enabled
        && normalize(Path::new(&entry.command)) == normalize(Path::new(command))
        && entry.args == args
        && entry.cwd.is_none()
        && entry.url.is_none()
        && entry.headers.is_empty()
        && entry.env.is_empty()
        && entry.extra_fields.is_empty()
}

fn entry_looks_managed(entry: &ServerConfig) -> bool {
    if entry.args.len() != 1 || entry.args[0] != "mcp-agent" {
        return false;
    }
    let name = Path::new(&entry.command)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name == "agentgate-serve" || name == "agentgate-serve.exe"
}

fn mcp_state_for(
    entry: Option<&ServerConfig>,
    desired: &ServerConfig,
    managed: Option<&ManagedHost>,
    parse_error: Option<&str>,
) -> &'static str {
    if parse_error.is_some() {
        return "error";
    }
    let Some(entry) = entry else {
        return "not_configured";
    };
    if entry_matches(entry, &desired.command, &desired.args) {
        return "configured";
    }
    if let Some(managed) = managed {
        if let (Some(command), Some(args)) = (&managed.mcp_command, &managed.mcp_args) {
            if entry_matches(entry, command, args) {
                return "stale";
            }
        }
    }
    if entry_looks_managed(entry) {
        return "stale";
    }
    "conflict"
}

// ------------------------------------------------------------ skill helpers

fn skill_dir_for(home: &Path, spec: &HostSpec) -> Option<PathBuf> {
    let source = spec.skill_source?;
    if spec.skill_dir_in_root {
        return Some(host_root(home, spec).join("skills").join(SKILL_ID));
    }
    Some(skills::skills_root(home, source)?.join(SKILL_ID))
}

fn release_hashes() -> BTreeMap<String, String> {
    skill_files()
        .into_iter()
        .map(|(rel, content)| (rel.to_string(), sha256_hex(content.as_bytes())))
        .collect()
}

fn collect_dir_files(dir: &Path, base: &Path, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_dir_files(&path, base, out);
        } else if meta.is_file() {
            if let Ok(rel) = path.strip_prefix(base) {
                if let Ok(bytes) = std::fs::read(&path) {
                    out.insert(rel.to_string_lossy().replace('\\', "/"), sha256_hex(&bytes));
                }
            }
        }
    }
}

fn current_skill_hashes(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    collect_dir_files(dir, dir, &mut out);
    out
}

/// skill_state 与 skill_version。返回值: (state, current_version_if_managed, installed_hashes)
fn skill_state_for(
    home: &Path,
    spec: &HostSpec,
    managed: Option<&ManagedHost>,
) -> (String, Option<String>, Option<BTreeMap<String, String>>) {
    let Some(dir) = skill_dir_for(home, spec) else {
        return ("unsupported".into(), None, None);
    };
    if !dir.is_dir() {
        return ("not_installed".into(), None, None);
    }
    let current = current_skill_hashes(&dir);
    if current.is_empty() {
        return ("not_installed".into(), None, None);
    }
    let release = release_hashes();
    if current == release {
        return (
            "installed".into(),
            Some(SKILL_VERSION.into()),
            Some(current),
        );
    }
    if let Some(managed) = managed {
        if !managed.skill_files.is_empty()
            && current == managed.skill_files
            && managed.skill_version.as_deref() == Some(SKILL_VERSION)
        {
            return (
                "installed".into(),
                Some(SKILL_VERSION.into()),
                Some(current),
            );
        }
        if !managed.skill_files.is_empty() && current == managed.skill_files {
            return (
                "update_available".into(),
                managed.skill_version.clone(),
                Some(current),
            );
        }
    }
    ("modified".into(), None, Some(current))
}

fn reject_symlink_tree(dir: &Path, rel: &str) -> Result<(), AppError> {
    let mut current = dir.to_path_buf();
    for part in Path::new(rel).components() {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(AppError::new(
                    codes::AGENT_GATEWAY_MCP_CONFLICT,
                    format!(
                        "refusing to write through symlink in skill path: {}",
                        current.display()
                    ),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => {
                return Err(AppError::new(
                    codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                    format!("cannot inspect {}: {e}", current.display()),
                ));
            }
        }
    }
    Ok(())
}

fn write_skill_files(dir: &Path) -> Result<(), AppError> {
    let root = dir
        .parent()
        .ok_or_else(|| AppError::internal("skill dir has no parent"))?;
    std::fs::create_dir_all(root).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create skills directory: {e}"),
        )
    })?;
    if dir.exists() {
        let meta = std::fs::symlink_metadata(dir).map_err(|e| {
            AppError::new(
                codes::AGENT_GATEWAY_MCP_CONFLICT,
                format!("cannot inspect skill dir: {e}"),
            )
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(AppError::new(
                codes::AGENT_GATEWAY_MCP_CONFLICT,
                "skill path is a symlink or not a directory; refusing to write through it",
            ));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create skill dir: {e}"),
        )
    })?;
    for (rel, content) in skill_files() {
        reject_symlink_tree(dir, rel)?;
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::new(
                    codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                    format!("cannot create skill subdir: {e}"),
                )
            })?;
        }
        fsutil::atomic_write(&path, content.as_bytes(), None).map_err(|e| {
            AppError::new(
                codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                format!("cannot write skill file {}: {e}", path.display()),
            )
        })?;
    }
    // 写后校验。
    let written = current_skill_hashes(dir);
    if written != release_hashes() {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            "skill files could not be verified after writing",
        ));
    }
    Ok(())
}

fn backup_skill_dir(data_dir: &Path, host_id: &str, dir: &Path) -> Result<PathBuf, AppError> {
    let dirs = backups_dir(data_dir);
    std::fs::create_dir_all(&dirs).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create backup dir: {e}"),
        )
    })?;
    let target = dirs.join(format!(
        "{host_id}-skill-{}-{}",
        chrono::Utc::now().format("%Y%m%d-%H%M%S"),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&target).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot create skill backup dir: {e}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700));
    }
    copy_skill_tree_checked(dir, dir, &target)?;
    Ok(target)
}

fn copy_skill_tree_checked(source: &Path, base: &Path, target: &Path) -> Result<(), AppError> {
    let entries = std::fs::read_dir(source).map_err(|e| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("cannot read skill dir {} for backup: {e}", source.display()),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| {
            AppError::new(
                codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                format!("cannot read skill backup entry: {e}"),
            )
        })?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            AppError::new(
                codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                format!("cannot inspect skill backup entry {}: {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(AppError::new(
                codes::AGENT_GATEWAY_MCP_CONFLICT,
                format!(
                    "refusing to back up through symlink in skill dir: {}",
                    path.display()
                ),
            ));
        }
        if meta.is_dir() {
            copy_skill_tree_checked(&path, base, target)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| AppError::internal(format!("skill backup path error: {e}")))?;
            let dest = target.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    AppError::new(
                        codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                        format!("cannot create backup subdir: {e}"),
                    )
                })?;
            }
            let bytes = std::fs::read(&path).map_err(|e| {
                AppError::new(
                    codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                    format!("cannot read skill file {} for backup: {e}", path.display()),
                )
            })?;
            fsutil::atomic_write(&dest, &bytes, Some(0o600)).map_err(|e| {
                AppError::new(
                    codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                    format!("cannot write skill backup {}: {e}", dest.display()),
                )
            })?;
            let copied = std::fs::read(&dest).map_err(|e| {
                AppError::new(
                    codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                    format!("cannot verify skill backup {}: {e}", dest.display()),
                )
            })?;
            if copied != bytes {
                return Err(AppError::new(
                    codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                    format!("skill backup verification failed for {}", dest.display()),
                ));
            }
        }
    }
    Ok(())
}

fn remove_skill_dir(dir: &Path) -> Result<(), AppError> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| {
            AppError::new(
                codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                format!("cannot remove skill dir: {e}"),
            )
        })?;
    }
    Ok(())
}

// ------------------------------------------------------------ public API

async fn probe_host(
    spec: &HostSpec,
    explicit: Option<&Path>,
) -> (bool, Option<String>, Option<String>, Option<String>) {
    let rules = DiscoveryRules {
        bin_names: vec![spec.bin.to_string()],
        env_override: Some(spec.env_override.to_string()),
        version_args: spec.version_args.iter().map(|s| s.to_string()).collect(),
        version_pattern: spec.version_pattern.map(str::to_string),
        probe_timeout_secs: 5,
    };
    let result = discovery::discover_binary(&rules, explicit, true, None).await;
    (
        result.executable.is_some() && result.status.is_usable(),
        result.version,
        result.executable.map(|p| p.to_string_lossy().to_string()),
        result.error,
    )
}

const REQUIRED_MCP_TOOLS: [&str; 6] = [
    "agent_list",
    "agent_run",
    "agent_continue",
    "agent_status",
    "agent_wait",
    "agent_cancel",
];

fn verification_state_from_parts(
    spec: &HostSpec,
    mcp_state: &str,
    skill_state: &str,
    managed: Option<&ManagedHost>,
) -> String {
    if matches!(mcp_state, "error" | "conflict") || skill_state == "modified" {
        return "broken".into();
    }
    let mcp_present = matches!(mcp_state, "configured" | "stale");
    let skill_present = matches!(skill_state, "installed" | "update_available");
    let skill_required = spec.mode == "mcp+skill";
    let ready = mcp_state == "configured"
        && (!skill_required || skill_state == "installed")
        && !matches!(spec.mode, "cli_only" | "unsupported");
    if ready {
        if let Some(managed) = managed {
            if managed.verification_ok && managed.verification_state.as_deref() == Some("verified")
            {
                return "verified".into();
            }
            if let Some(state) = managed.verification_state.as_deref() {
                if matches!(state, "reload_required" | "broken") {
                    return state.to_string();
                }
            }
        }
        return "configured".into();
    }
    if mcp_present || skill_present {
        return "partially_configured".into();
    }
    "not_configured".into()
}

fn host_base_env(
    cmd: &mut TokioCommand,
    home: &Path,
    root_env: Option<&str>,
    host_root: Option<&Path>,
) {
    cmd.env_clear();
    for key in [
        "PATH", "TMPDIR", "TEMP", "TMP", "LANG", "LC_ALL", "LC_CTYPE", "SHELL", "USER", "LOGNAME",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("HOME", home);
    if let (Some(name), Some(root)) = (root_env, host_root) {
        cmd.env(name, root);
    }
}

fn host_command(
    executable: &Path,
    args: &[String],
    home: &Path,
    root_env: Option<&str>,
    host_root: Option<&Path>,
    cwd: &Path,
) -> TokioCommand {
    let mut cmd = TokioCommand::new(executable);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    host_base_env(&mut cmd, home, root_env, host_root);
    cmd
}

async fn run_command_capture(mut cmd: TokioCommand) -> Result<(bool, String, String), String> {
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    let output = tokio::time::timeout(Duration::from_secs(15), async move {
        child.wait_with_output().await
    })
    .await;
    match output {
        Ok(Ok(output)) => Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("command timed out".into()),
    }
}

fn short_detail(text: &str) -> String {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(text)
        .trim()
        .chars()
        .take(300)
        .collect()
}

async fn approve_host_skill(
    spec: &HostSpec,
    executable: &Path,
    home: &Path,
    data_dir: &Path,
) -> Result<(), String> {
    let Some(prefix) = spec.skill_trust_args else {
        return Ok(());
    };
    let source = spec
        .skill_source
        .ok_or_else(|| "host has no skill source".to_string())?;
    let definition = format!("{source}/skills/{SKILL_ID}");
    let mut args: Vec<String> = prefix.iter().map(|item| item.to_string()).collect();
    args.push(definition);
    args.push("--yes".into());
    let root = spec.home_env.map(|_| host_root(home, spec));
    let cmd = host_command(
        executable,
        &args,
        home,
        spec.home_env,
        root.as_deref(),
        data_dir,
    );
    let (ok, stdout, stderr) = run_command_capture(cmd).await?;
    if ok {
        Ok(())
    } else {
        Err(short_detail(if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        }))
    }
}

async fn revoke_host_skill(
    spec: &HostSpec,
    executable: &Path,
    home: &Path,
    data_dir: &Path,
) -> Result<(), String> {
    let Some(revoke) = spec.skill_trust_revoke_args else {
        return Ok(());
    };
    let source = spec
        .skill_source
        .ok_or_else(|| "host has no skill source".to_string())?;
    let definition = format!("{source}/skills/{SKILL_ID}");
    let mut args: Vec<String> = revoke.iter().map(|item| item.to_string()).collect();
    args.push(definition);
    let root = spec.home_env.map(|_| host_root(home, spec));
    let cmd = host_command(
        executable,
        &args,
        home,
        spec.home_env,
        root.as_deref(),
        data_dir,
    );
    let (ok, stdout, stderr) = run_command_capture(cmd).await?;
    if ok {
        Ok(())
    } else {
        Err(short_detail(if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        }))
    }
}

struct SkillProbeOutcome {
    loadable: bool,
    reload_required: bool,
    detail: String,
}

async fn probe_host_skill(
    spec: &HostSpec,
    executable: &Path,
    home: &Path,
    data_dir: &Path,
) -> SkillProbeOutcome {
    let Some(probe) = spec.skill_probe_args else {
        return SkillProbeOutcome {
            loadable: false,
            reload_required: false,
            detail: "host exposes no live skill probe".into(),
        };
    };
    let root = host_root(home, spec);
    let args: Vec<String> = probe.iter().map(|item| item.to_string()).collect();
    let cmd = host_command(
        executable,
        &args,
        home,
        spec.home_env,
        Some(&root),
        data_dir,
    );
    let outcome = match run_command_capture(cmd).await {
        Ok((true, stdout, _)) => match serde_json::from_str::<serde_json::Value>(&stdout) {
            Ok(value) => {
                let entries = value
                    .get("skills")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let matching: Vec<&serde_json::Value> = entries
                    .iter()
                    .filter(|entry| {
                        entry.get("name").and_then(serde_json::Value::as_str) == Some(SKILL_ID)
                    })
                    .collect();
                if matching.is_empty() {
                    SkillProbeOutcome {
                        loadable: false,
                        reload_required: false,
                        detail: "agent-delegate is not discovered by the host".into(),
                    }
                } else if let Some(entry) = matching.iter().find(|entry| {
                    entry.get("status").and_then(serde_json::Value::as_str) == Some("available")
                }) {
                    let source = entry
                        .get("source")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    SkillProbeOutcome {
                        loadable: true,
                        reload_required: false,
                        detail: format!("agent-delegate is loadable from {source}"),
                    }
                } else {
                    let entry = matching[0];
                    let status = entry
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unavailable");
                    let reason = entry
                        .get("reason")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let reload_required =
                        status == "untrusted" || matches!(reason, "unapproved" | "changed");
                    SkillProbeOutcome {
                        loadable: false,
                        reload_required,
                        detail: if reason.is_empty() {
                            format!("agent-delegate is {status}")
                        } else {
                            format!("agent-delegate is {status} ({reason})")
                        },
                    }
                }
            }
            Err(error) => SkillProbeOutcome {
                loadable: false,
                reload_required: false,
                detail: format!("skills list returned invalid JSON: {error}"),
            },
        },
        Ok((false, _, stderr)) => SkillProbeOutcome {
            loadable: false,
            reload_required: false,
            detail: format!("skills list failed: {}", short_detail(&stderr)),
        },
        Err(error) => SkillProbeOutcome {
            loadable: false,
            reload_required: false,
            detail: format!("skills list failed: {error}"),
        },
    };
    outcome
}

async fn mcp_send(
    stdin: &mut tokio::process::ChildStdin,
    message: serde_json::Value,
) -> Result<(), String> {
    let mut line = serde_json::to_string(&message).map_err(|e| e.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())
}

async fn mcp_response(
    reader: &mut tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    id: u64,
) -> Result<serde_json::Value, String> {
    loop {
        let line = tokio::time::timeout(Duration::from_secs(8), reader.next_line())
            .await
            .map_err(|_| "timed out waiting for MCP response".to_string())?
            .map_err(|e| e.to_string())?;
        let Some(line) = line else {
            return Err("MCP server closed stdout".to_string());
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if value.get("id") == Some(&serde_json::json!(id)) {
            return Ok(value);
        }
    }
}

async fn probe_mcp_tools(
    command: &str,
    args: &[String],
    home: &Path,
) -> Result<Vec<String>, String> {
    let mut cmd = TokioCommand::new(command);
    cmd.args(args)
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    host_base_env(&mut cmd, home, None, None);
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "MCP server has no stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "MCP server has no stdout".to_string())?;
    let mut reader = tokio::io::BufReader::new(stdout).lines();
    let initialize = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "muxlayer-host-verify", "version": "0.1"}
        }
    });
    mcp_send(&mut stdin, initialize).await?;
    let init = mcp_response(&mut reader, 1).await?;
    let server_name = init
        .pointer("/result/serverInfo/name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if server_name != "muxlayer-agent-gateway" {
        return Err(format!(
            "initialize returned unexpected server `{server_name}`"
        ));
    }
    mcp_send(
        &mut stdin,
        serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}),
    )
    .await?;
    mcp_send(
        &mut stdin,
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    )
    .await?;
    let listed = mcp_response(&mut reader, 2).await?;
    let tools: Vec<String> = listed
        .pointer("/result/tools")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let _ = child.kill().await;
    Ok(tools)
}

fn base_status(
    home: &Path,
    _data_dir: &Path,
    serve: &Path,
    spec: &HostSpec,
    managed: &ManagedState,
) -> HostIntegrationStatus {
    let desired = desired_server(serve);
    let managed_host = managed.hosts.get(spec.id);
    let mcp_path = host_mcp_path(home, spec);
    let (mcp_state, mcp_error) = match McpFile::open(home, spec) {
        Ok(file) => {
            let entry = file.entry(MCP_SERVER_NAME).ok().flatten();
            let state = mcp_state_for(
                entry.as_ref(),
                &desired,
                managed_host,
                file.parse_error().as_deref(),
            );
            (state.to_string(), file.parse_error())
        }
        Err(error) => {
            if matches!(spec.mcp, HostMcp::Unsupported) {
                ("unsupported".to_string(), None)
            } else {
                ("error".to_string(), Some(error.message))
            }
        }
    };
    let (skill_state, skill_version, _) = skill_state_for(home, spec, managed_host);
    let skill_path = skill_dir_for(home, spec).map(|p| p.to_string_lossy().to_string());
    let verification_state =
        verification_state_from_parts(spec, &mcp_state, &skill_state, managed_host);
    let show_probe = matches!(
        verification_state.as_str(),
        "verified" | "reload_required" | "broken"
    );
    let verification_detail = if show_probe {
        managed_host.and_then(|m| m.verification_detail.clone())
    } else {
        None
    };
    let mcp_tools_verified = show_probe && managed_host.is_some_and(|m| m.mcp_tools_verified);
    let skill_loadable = show_probe
        .then(|| managed_host.and_then(|m| m.skill_loadable))
        .flatten();
    let mut warnings = Vec::new();
    if mcp_state == "conflict" {
        warnings.push(format!(
            "An existing `{MCP_SERVER_NAME}` MCP server is not managed by MuxLayer; it was left untouched. Use repair to replace it explicitly."
        ));
    }
    if mcp_state == "stale" {
        warnings.push(
            "The MuxLayer MCP entry points to an old executable path; setup will update it.".into(),
        );
    }
    if skill_state == "modified" {
        warnings.push(
            "The installed agent-delegate skill was modified; use repair to overwrite it.".into(),
        );
    }
    if mcp_state == "error" {
        if let Some(error) = &mcp_error {
            warnings.push(format!("Config could not be parsed: {error}"));
        }
    }
    HostIntegrationStatus {
        host_id: spec.id.into(),
        name: spec.name.into(),
        installed: false,
        version: None,
        executable: None,
        integration_mode: spec.mode.into(),
        mcp_state,
        skill_state,
        skill_version,
        ready: false,
        verification_state,
        verification_detail,
        mcp_tools_verified,
        skill_loadable,
        config_path: mcp_path.map(|p| p.to_string_lossy().to_string()),
        skill_path,
        requires_reload: false,
        can_setup: false,
        can_remove: false,
        warnings,
        error: mcp_error,
    }
}

/// 所有宿主接入状态（真实探测安装版本 + 读取当前配置/Skill）。
pub async fn host_statuses(
    home: &Path,
    data_dir: &Path,
    serve: &Path,
) -> Vec<HostIntegrationStatus> {
    let managed = load_managed(data_dir);
    let specs = hosts();
    let overrides =
        crate::agent_gateway::settings::load_agent_overrides(data_dir).unwrap_or_default();
    let mut statuses = Vec::new();
    for spec in &specs {
        let mut status = base_status(home, data_dir, serve, spec, &managed);
        let explicit = overrides.get(spec.id);
        let (installed, version, executable, probe_error) =
            probe_host(spec, explicit.map(|p| p.as_path())).await;
        status.installed = installed;
        status.version = version;
        status.executable = executable;
        let supports_setup = matches!(spec.mode, "mcp+skill" | "mcp_only");
        status.can_setup = installed && supports_setup;
        let mcp_present = matches!(
            status.mcp_state.as_str(),
            "configured" | "stale" | "conflict"
        );
        let skill_present = matches!(
            status.skill_state.as_str(),
            "installed" | "update_available" | "modified"
        );
        status.can_remove = mcp_present || skill_present;
        status.ready = status.mcp_state == "configured"
            && (status.skill_state == "installed" || spec.mode == "mcp_only");
        status.requires_reload = status.ready || mcp_present || skill_present;
        if let Some(error) = probe_error {
            if status.error.is_none() {
                status.error = Some(error);
            }
        }
        if spec.mode == "cli_only" {
            status.warnings.push(
                "This host can use the agentgate-serve CLI contract; automatic MCP/skill installation is not verified for this version."
                    .into(),
            );
        }
        if spec.mode == "unsupported" {
            status
                .warnings
                .push("Host integration is not available for this host in R0.".into());
        }
        statuses.push(status);
    }
    statuses
}

pub async fn setup_host(
    home: &Path,
    data_dir: &Path,
    serve: &Path,
    host_id: &str,
    repair: bool,
) -> Result<HostSetupOutcome, AppError> {
    let spec = spec(host_id)?;
    if !matches!(spec.mode, "mcp+skill" | "mcp_only") {
        return Err(AppError::validation(format!(
            "{} does not support one-click setup in R0 ({})",
            spec.name, spec.mode
        )));
    }
    if !serve.is_absolute() || !serve.is_file() {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_CLI_NOT_FOUND,
            "agentgate-serve path is missing or not absolute",
        ));
    }
    let overrides =
        crate::agent_gateway::settings::load_agent_overrides(data_dir).unwrap_or_default();
    let explicit = overrides.get(spec.id);
    let (installed, _, executable, _) = probe_host(&spec, explicit.map(|p| p.as_path())).await;
    let _config_lock = fsutil::lock_client_configs();
    if !installed {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_CLIENT_NOT_INSTALLED,
            format!("{} CLI is not installed", spec.name),
        ));
    }
    let mut managed_state = load_managed(data_dir);
    let mut managed_host = managed_state
        .hosts
        .get(spec.id)
        .cloned()
        .unwrap_or_default();
    let desired = desired_server(serve);
    let mut outcome = HostSetupOutcome {
        host_id: spec.id.into(),
        action: "configured".into(),
        mcp_state: String::new(),
        skill_state: String::new(),
        mcp_changed: false,
        skill_changed: false,
        skill_version: None,
        skill_trusted: false,
        verification_state: String::new(),
        verification_detail: None,
        mcp_tools_verified: false,
        skill_loadable: None,
        backup_paths: Vec::new(),
        warnings: Vec::new(),
        message: String::new(),
    };

    // ---- MCP ----
    let mut file = McpFile::open(home, &spec)?;
    let path = file.path();
    if file.parse_error().is_none() {
        let existing = file.entry(MCP_SERVER_NAME)?;
        let state = mcp_state_for(existing.as_ref(), &desired, Some(&managed_host), None);
        match state {
            "configured" => {
                outcome.mcp_state = "configured".into();
            }
            "conflict" if !repair => {
                return Err(AppError::new(
                    codes::AGENT_GATEWAY_MCP_CONFLICT,
                    format!(
                        "{} already has an MCP server named `{MCP_SERVER_NAME}` that MuxLayer does not manage; nothing was changed",
                        spec.name
                    ),
                ));
            }
            "stale" | "conflict" | "not_configured" => {
                let original_bytes = file.original_bytes();
                if let Some(bytes) = &original_bytes {
                    let backup = backup_bytes(data_dir, spec.id, "mcp", bytes)?;
                    outcome
                        .backup_paths
                        .push(backup.to_string_lossy().to_string());
                }
                file.set_entry(MCP_SERVER_NAME, &desired)?;
                let rendered = file.render()?;
                let mode = if original_bytes.is_some() {
                    None
                } else {
                    Some(0o600)
                };
                let write_result = (|| -> Result<(), AppError> {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            AppError::new(
                                codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                                format!("cannot create config dir: {e}"),
                            )
                        })?;
                    }
                    fsutil::atomic_write(&path, rendered.as_bytes(), mode).map_err(|e| {
                        AppError::new(
                            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                            format!("cannot write {}: {e}", path.display()),
                        )
                    })?;
                    // 写后重新解析并校验条目。
                    let reread = McpFile::open(home, &spec)?;
                    let entry = reread.entry(MCP_SERVER_NAME)?;
                    if !entry
                        .as_ref()
                        .is_some_and(|e| entry_matches(e, &desired.command, &desired.args))
                    {
                        return Err(AppError::new(
                            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                            "MCP config could not be verified after writing",
                        ));
                    }
                    Ok(())
                })();
                if let Err(error) = write_result {
                    let _ = restore_file(&path, original_bytes.as_deref());
                    return Err(error);
                }
                managed_host.mcp_command = Some(desired.command.clone());
                managed_host.mcp_args = Some(desired.args.clone());
                managed_host.updated_at = now();
                outcome.mcp_changed = true;
                outcome.mcp_state = "configured".into();
                if state == "conflict" {
                    outcome.action = "repaired".into();
                } else if state == "stale" {
                    outcome.action = "updated".into();
                }
            }
            _ => unreachable!(),
        }
    } else {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_CONFIG_UNREADABLE,
            format!(
                "{} config could not be parsed; nothing was changed",
                spec.name
            ),
        ));
    }

    // ---- Skill ----
    let mut trusted_skill_dir: Option<PathBuf> = None;
    if let Some(skill_dir) = skill_dir_for(home, &spec) {
        let state = skill_state_for(home, &spec, Some(&managed_host));
        match state.0.as_str() {
            "installed" => {
                outcome.skill_state = "installed".into();
                outcome.skill_version = Some(SKILL_VERSION.into());
            }
            "not_installed" => {
                write_skill_files(&skill_dir)?;
                outcome.skill_changed = true;
                outcome.skill_state = "installed".into();
                outcome.skill_version = Some(SKILL_VERSION.into());
            }
            "update_available" => {
                let backup = backup_skill_dir(data_dir, spec.id, &skill_dir)?;
                outcome
                    .backup_paths
                    .push(backup.to_string_lossy().to_string());
                write_skill_files(&skill_dir)?;
                outcome.skill_changed = true;
                outcome.skill_state = "installed".into();
                outcome.skill_version = Some(SKILL_VERSION.into());
                if outcome.action == "configured" {
                    outcome.action = "updated".into();
                }
            }
            "modified" if repair => {
                let backup = backup_skill_dir(data_dir, spec.id, &skill_dir)?;
                outcome
                    .backup_paths
                    .push(backup.to_string_lossy().to_string());
                write_skill_files(&skill_dir)?;
                outcome.skill_changed = true;
                outcome.skill_state = "installed".into();
                outcome.skill_version = Some(SKILL_VERSION.into());
                outcome.action = "repaired".into();
            }
            "modified" => {
                outcome.warnings.push(
                    "The existing agent-delegate skill was modified by the user; it was not overwritten. Use repair to replace it."
                        .into(),
                );
                outcome.skill_state = "modified".into();
            }
            other => {
                outcome.skill_state = other.to_string();
            }
        }
        if outcome.skill_state == "installed" {
            managed_host.skill_version = Some(SKILL_VERSION.into());
            managed_host.skill_files = release_hashes();
            managed_host.skill_dir = Some(skill_dir.to_string_lossy().to_string());
            managed_host.updated_at = now();
            trusted_skill_dir = Some(skill_dir);
        }
    } else {
        outcome.skill_state = "unsupported".into();
    }

    managed_host.verification_ok = false;
    managed_host.verification_state = None;
    managed_host.verification_detail = None;
    managed_host.mcp_tools_verified = false;
    managed_host.skill_loadable = None;
    managed_state
        .hosts
        .insert(spec.id.to_string(), managed_host);
    managed_state.schema = 1;
    save_managed(data_dir, &managed_state)?;

    if outcome.action == "configured" && !outcome.mcp_changed && !outcome.skill_changed {
        outcome.action = "already_configured".into();
        outcome.message = format!(
            "{} integration was already configured; nothing changed.",
            spec.name
        );
    } else {
        outcome.message = format!(
            "{} integration saved (MCP: {}, Skill: {}). Restart {} or start a new session to load it.",
            spec.name, outcome.mcp_state, outcome.skill_state, spec.name
        );
    }
    drop(_config_lock);
    // Approve exactly the release skill bytes through the host's own
    // per-definition trust command. User-modified bytes are never approved.
    // (Runs outside the config lock: the host CLI has its own store lock.)
    if let Some(skill_dir) = trusted_skill_dir.as_ref() {
        if spec.skill_trust_args.is_some()
            && spec.skill_source.is_some()
            && current_skill_hashes(skill_dir) == release_hashes()
        {
            if let Some(exe) = executable.as_deref() {
                match approve_host_skill(&spec, Path::new(exe), home, data_dir).await {
                    Ok(()) => outcome.skill_trusted = true,
                    Err(detail) => {
                        let definition = format!(
                            "{}/skills/{}",
                            spec.skill_source.unwrap_or_default(),
                            SKILL_ID
                        );
                        outcome.warnings.push(format!(
                            "{} skill was installed but could not be trusted automatically: {}. Approve it with `trust allow --definition {definition}`.",
                            spec.name, detail
                        ));
                    }
                }
            }
        }
    }
    if let Ok(verification) = verify_host(home, data_dir, serve, host_id).await {
        outcome.verification_state = verification.verification_state.clone();
        outcome.verification_detail = if verification.details.is_empty() {
            None
        } else {
            Some(verification.details.join(" "))
        };
        outcome.mcp_tools_verified = verification.mcp_tools_verified;
        outcome.skill_loadable = verification.skill_loadable;
        if verification.verification_state != "verified" {
            outcome.warnings.push(format!(
                "Live verification: {}{}",
                verification.verification_state,
                if verification.details.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", verification.details.join(" "))
                }
            ));
        }
    }
    Ok(outcome)
}

fn restore_file(path: &Path, original: Option<&[u8]>) -> Result<(), AppError> {
    match original {
        Some(bytes) => fsutil::atomic_write(path, bytes, None).map_err(|e| {
            AppError::new(
                codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                format!("could not restore {}: {e}", path.display()),
            )
        }),
        None => {
            if path.exists() {
                std::fs::remove_file(path).map_err(|e| {
                    AppError::new(
                        codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                        format!("could not remove {}: {e}", path.display()),
                    )
                })?;
            }
            Ok(())
        }
    }
}

/// 移除 MuxLayer 管理的 MCP 条目与未修改的 agent-delegate Skill。
/// 用户修改过的内容默认保留（force=true 才强制移除/覆盖前会备份）。
pub async fn remove_host(
    home: &Path,
    data_dir: &Path,
    serve: &Path,
    host_id: &str,
    force: bool,
) -> Result<HostSetupOutcome, AppError> {
    let spec = spec(host_id)?;
    let executable = if spec.skill_trust_args.is_some() {
        let overrides =
            crate::agent_gateway::settings::load_agent_overrides(data_dir).unwrap_or_default();
        let explicit = overrides.get(spec.id);
        let (_, _, executable, _) = probe_host(&spec, explicit.map(|p| p.as_path())).await;
        executable
    } else {
        None
    };
    let _config_lock = fsutil::lock_client_configs();
    let mut managed_state = load_managed(data_dir);
    let managed_host = managed_state.hosts.get(spec.id).cloned();
    let desired = desired_server(serve);
    let mut outcome = HostSetupOutcome {
        host_id: spec.id.into(),
        action: "removed".into(),
        mcp_state: "not_configured".into(),
        skill_state: "not_installed".into(),
        mcp_changed: false,
        skill_changed: false,
        skill_version: None,
        skill_trusted: false,
        verification_state: "not_configured".into(),
        verification_detail: None,
        mcp_tools_verified: false,
        skill_loadable: None,
        backup_paths: Vec::new(),
        warnings: Vec::new(),
        message: String::new(),
    };
    let mut removed_any = false;

    // ---- MCP ----
    if !matches!(spec.mcp, HostMcp::Unsupported) {
        let mut file = McpFile::open(home, &spec)?;
        if let Some(existing) = file.entry(MCP_SERVER_NAME)? {
            let managed = entry_matches(&existing, &desired.command, &desired.args)
                || managed_host
                    .as_ref()
                    .and_then(|m| m.mcp_command.as_ref().zip(m.mcp_args.as_ref()))
                    .is_some_and(|(c, a)| entry_matches(&existing, c, a))
                || entry_looks_managed(&existing);
            if managed || force {
                let path = file.path();
                let original_bytes = file.original_bytes();
                if let Some(bytes) = &original_bytes {
                    let backup = backup_bytes(data_dir, spec.id, "mcp-remove", bytes)?;
                    outcome
                        .backup_paths
                        .push(backup.to_string_lossy().to_string());
                }
                file.remove_entry(MCP_SERVER_NAME)?;
                let rendered = file.render()?;
                let write = (|| -> Result<(), AppError> {
                    fsutil::atomic_write(&path, rendered.as_bytes(), None).map_err(|e| {
                        AppError::new(
                            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                            format!("cannot write {}: {e}", path.display()),
                        )
                    })?;
                    let reread = McpFile::open(home, &spec)?;
                    if reread.entry(MCP_SERVER_NAME)?.is_some() {
                        return Err(AppError::new(
                            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
                            "MCP entry could not be removed",
                        ));
                    }
                    Ok(())
                })();
                if let Err(error) = write {
                    let _ = restore_file(&path, original_bytes.as_deref());
                    return Err(error);
                }
                outcome.mcp_changed = true;
                removed_any = true;
            } else {
                outcome.warnings.push(format!(
                    "The `{MCP_SERVER_NAME}` MCP entry in {} was modified by the user; it was kept. Use force remove to delete it.",
                    spec.name
                ));
                outcome.mcp_state = "conflict".into();
            }
        }
    } else {
        outcome.mcp_state = "unsupported".into();
    }

    // ---- Skill ----
    let mut revoke_trust = false;
    if let Some(skill_dir) = skill_dir_for(home, &spec) {
        let (state, _, _) = skill_state_for(home, &spec, managed_host.as_ref());
        match state.as_str() {
            "installed" | "update_available" => {
                remove_skill_dir(&skill_dir)?;
                outcome.skill_changed = true;
                removed_any = true;
                outcome.skill_state = "not_installed".into();
                revoke_trust = spec.skill_trust_args.is_some();
            }
            "modified" if force => {
                let backup = backup_skill_dir(data_dir, spec.id, &skill_dir)?;
                outcome
                    .backup_paths
                    .push(backup.to_string_lossy().to_string());
                remove_skill_dir(&skill_dir)?;
                outcome.skill_changed = true;
                removed_any = true;
                outcome.skill_state = "not_installed".into();
                revoke_trust = spec.skill_trust_args.is_some();
            }
            "modified" => {
                outcome.warnings.push(
                    "The agent-delegate skill was modified by the user; it was kept. Use force remove to delete it."
                        .into(),
                );
                outcome.skill_state = "modified".into();
            }
            "not_installed" | "unsupported" => {
                outcome.skill_state = state;
            }
            _ => {}
        }
    } else {
        outcome.skill_state = "unsupported".into();
    }

    if removed_any {
        if let Some(host) = managed_state.hosts.get_mut(spec.id) {
            host.mcp_command = None;
            host.mcp_args = None;
            host.skill_version = None;
            host.skill_files.clear();
            host.skill_dir = None;
            host.updated_at = now();
        }
        save_managed(data_dir, &managed_state)?;
        outcome.action = "removed".into();
        outcome.message = format!("Removed MuxLayer integration from {}.", spec.name);
    } else {
        outcome.action = "already_removed".into();
        outcome.message = format!(
            "No managed MuxLayer integration was found for {}.",
            spec.name
        );
    }
    drop(_config_lock);
    if revoke_trust {
        if let Some(exe) = executable.as_deref() {
            if let Err(detail) = revoke_host_skill(&spec, Path::new(exe), home, data_dir).await {
                outcome.warnings.push(format!(
                    "Skill was removed but its trust record could not be revoked: {detail}"
                ));
            }
        }
    }
    Ok(outcome)
}

/// 校验当前配置/Skill 是否与当前候选 CLI 一致（不执行宿主）。
pub async fn verify_host(
    home: &Path,
    data_dir: &Path,
    serve: &Path,
    host_id: &str,
) -> Result<HostVerification, AppError> {
    let spec = spec(host_id)?;
    let desired = desired_server(serve);
    let mut details = Vec::new();
    let (
        config_valid,
        mcp_configured,
        gateway_entry_matches,
        skill_state,
        skill_installed,
        skill_matches_release,
    ) = {
        let _config_lock = fsutil::lock_client_configs();
        let managed = load_managed(data_dir);
        let (config_valid, mcp_configured, gateway_entry_matches) = if matches!(
            spec.mcp,
            HostMcp::Unsupported
        ) {
            (true, false, false)
        } else {
            match McpFile::open(home, &spec) {
                Ok(file) => {
                    let valid = file.parse_error().is_none();
                    let entry = file.entry(MCP_SERVER_NAME).ok().flatten();
                    let configured = entry.is_some();
                    let matches = entry
                        .as_ref()
                        .is_some_and(|e| entry_matches(e, &desired.command, &desired.args));
                    if !valid {
                        details.push("Config file could not be parsed.".into());
                    } else if !configured {
                        details.push("MuxLayer MCP entry is not configured.".into());
                    } else if !matches {
                        details.push(
                                "MuxLayer MCP entry does not point to the current agentgate-serve path."
                                    .into(),
                            );
                    }
                    (valid, configured, matches)
                }
                Err(error) => {
                    details.push(error.message);
                    (false, false, false)
                }
            }
        };
        let (skill_state, _, _) = skill_state_for(home, &spec, managed.hosts.get(spec.id));
        let skill_installed = skill_state == "installed";
        let skill_matches_release = skill_state == "installed";
        if spec.skill_source.is_some() && !skill_installed {
            details.push(format!("agent-delegate skill state: {skill_state}"));
        }
        (
            config_valid,
            mcp_configured,
            gateway_entry_matches,
            skill_state,
            skill_installed,
            skill_matches_release,
        )
    };

    // Live MCP handshake: the exact configured command must expose the six
    // Gateway tools. This verifies the entry rather than only its text.
    let mcp_tools_verified = if gateway_entry_matches {
        match probe_mcp_tools(&desired.command, &desired.args, home).await {
            Ok(tools) => {
                let missing: Vec<&str> = REQUIRED_MCP_TOOLS
                    .iter()
                    .filter(|name| !tools.iter().any(|tool| tool == *name))
                    .copied()
                    .collect();
                if missing.is_empty() {
                    true
                } else {
                    details.push(format!(
                        "MCP tools/list is missing required tools: {}",
                        missing.join(", ")
                    ));
                    false
                }
            }
            Err(error) => {
                details.push(format!("MCP tools/list handshake failed: {error}"));
                false
            }
        }
    } else {
        false
    };

    // Live skill-loadability check for hosts whose CLI exposes a structured
    // registry (CodeLeveler). Other hosts rely on the release-file match.
    let overrides =
        crate::agent_gateway::settings::load_agent_overrides(data_dir).unwrap_or_default();
    let explicit = overrides.get(spec.id);
    let (_, _, executable, _) = probe_host(&spec, explicit.map(|p| p.as_path())).await;
    let mut skill_loadable: Option<bool> = None;
    let mut skill_reload_required = false;
    if spec.skill_probe_args.is_some() && skill_installed {
        if let Some(exe) = executable.as_deref() {
            let probe = probe_host_skill(&spec, Path::new(exe), home, data_dir).await;
            skill_loadable = Some(probe.loadable);
            skill_reload_required = probe.reload_required;
            if !probe.loadable {
                details.push(probe.detail);
            }
        } else {
            skill_loadable = Some(false);
            details.push(
                "CodeLeveler executable could not be resolved for skill verification.".into(),
            );
        }
    }

    let skill_required = spec.mode == "mcp+skill";
    let verification_state = if !config_valid {
        "broken".to_string()
    } else if !gateway_entry_matches {
        if mcp_configured || skill_installed {
            "partially_configured".to_string()
        } else {
            "not_configured".to_string()
        }
    } else if skill_required && !skill_installed {
        if skill_state == "modified" {
            "broken".to_string()
        } else {
            "partially_configured".to_string()
        }
    } else if !mcp_tools_verified {
        "broken".to_string()
    } else if skill_loadable == Some(false) {
        if skill_reload_required {
            "reload_required".to_string()
        } else {
            "broken".to_string()
        }
    } else if !matches!(spec.mode, "mcp+skill" | "mcp_only") {
        "not_configured".to_string()
    } else {
        "verified".to_string()
    };
    let ok = verification_state == "verified";

    {
        let _config_lock = fsutil::lock_client_configs();
        let mut managed = load_managed(data_dir);
        // Persist verification even when the host was configured manually (or
        // host-integrations.json was lost); otherwise the next status refresh
        // discards the verified result and flips back to Configured.
        let host = managed.hosts.entry(spec.id.to_string()).or_default();
        host.verification_ok = ok;
        host.verification_state = Some(verification_state.clone());
        host.verification_detail = if details.is_empty() {
            None
        } else {
            Some(details.join(" "))
        };
        host.mcp_tools_verified = mcp_tools_verified;
        host.skill_loadable = skill_loadable;
        host.verified_at = Some(now());
        host.updated_at = now();
        managed.schema = 1;
        let _ = save_managed(data_dir, &managed);
    }
    Ok(HostVerification {
        host_id: spec.id.into(),
        config_valid,
        mcp_configured,
        gateway_entry_matches,
        skill_installed,
        skill_matches_release,
        mcp_tools_verified,
        skill_loadable,
        verification_state,
        ok,
        details,
    })
}

/// 从文件路径读取宿主配置位置（供 UI 展示）。
pub fn host_config_path(home: &Path, host_id: &str) -> Result<Option<String>, AppError> {
    let spec = spec(host_id)?;
    Ok(host_mcp_path(home, &spec).map(|p| p.to_string_lossy().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    const FAKE_MCP_SERVER: &str = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "muxlayer-agent-gateway", "version": "test"}}}), flush=True)
    elif method == "tools/list":
        tools = [{"name": n, "description": "", "inputSchema": {"type": "object"}} for n in ["agent_list", "agent_run", "agent_continue", "agent_status", "agent_wait", "agent_cancel"]]
        print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": {"tools": tools}}), flush=True)
"#;

    fn setup_env(base: &Path, serve: &Path) -> (PathBuf, PathBuf) {
        let home = base.join("home");
        let data = base.join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(serve, FAKE_MCP_SERVER).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(serve, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (home, data)
    }

    fn fake_leveler_bin(base: &Path, name: &str) -> PathBuf {
        let path = base.join(name);
        let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if "--version" in args:
    print("leveler 1.0.30")
    sys.exit(0)
home = os.environ.get("LEVELER_HOME", "")
skills_dir = os.path.join(home, "skills")
def marker(defn):
    return os.path.join(home, "trusted-" + defn.replace("/", "_"))
if args[:2] == ["trust", "allow"]:
    if "--definition" in args:
        defn = args[args.index("--definition") + 1]
        with open(marker(defn), "w") as f:
            f.write("ok")
    sys.exit(0)
if args[:2] == ["trust", "revoke-definition"]:
    defn = args[2] if len(args) > 2 else ""
    try:
        os.remove(marker(defn))
    except FileNotFoundError:
        sys.exit(1)
    sys.exit(0)
if args[:2] == ["skills", "list"]:
    skill_md = os.path.join(skills_dir, "agent-delegate", "SKILL.md")
    entry = {"name": "agent-delegate", "scope": "user", "source": "native", "disable_model_invocation": False, "slash_reserved": False, "user_invocable": True}
    if not os.path.isfile(skill_md):
        print(json.dumps({"problems": [], "skills": []}))
        sys.exit(0)
    if os.path.isfile(marker("leveler/skills/agent-delegate")):
        entry["status"] = "available"
    else:
        entry["status"] = "untrusted"
        entry["reason"] = "unapproved"
    print(json.dumps({"problems": [], "skills": [entry]}))
    sys.exit(0)
sys.exit(0)
"#;
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn fake_host_bin(base: &Path, name: &str, output: &str) -> PathBuf {
        let path = base.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{}'\n", output)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    #[serial(env)]
    fn setup_is_idempotent_preserves_other_config_and_removes_only_ours() {
        let base = tempfile::tempdir().unwrap();
        let serve = base.path().join("agentgate-serve");
        let (home, data) = setup_env(base.path(), &serve);
        let host_bin = fake_host_bin(base.path(), "fake-codex", "codex-cli 0.162.1");
        std::env::set_var("AGENTGATE_CODEX_BIN", &host_bin);
        // 既有用户配置：另一个 MCP server 与其它设置。
        let codex_dir = home.join(".codex");
        std::fs::create_dir_all(&codex_dir).unwrap();
        std::fs::write(
            codex_dir.join("config.toml"),
            "model = \"gpt-test\"\n\n[mcp_servers.other]\ncommand = \"other-mcp\"\nargs = [\"serve\"]\n",
        )
        .unwrap();
        // 既有其它 skill。
        let other_skill = home.join(".codex/skills/my-other-skill");
        std::fs::create_dir_all(&other_skill).unwrap();
        std::fs::write(other_skill.join("SKILL.md"), "---\nname: other\n---\nhi\n").unwrap();

        let outcome = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "codex", false))
            .unwrap();
        assert_eq!(outcome.action, "configured");
        assert!(outcome.mcp_changed && outcome.skill_changed);
        let config = std::fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(config.contains("model = \"gpt-test\""));
        assert!(config.contains("[mcp_servers.other]"));
        assert!(config.contains("[mcp_servers.muxlayer]"));
        assert!(config.contains("mcp-agent"));
        assert!(home.join(".codex/skills/agent-delegate/SKILL.md").is_file());
        assert!(home
            .join(".codex/skills/agent-delegate/references/recovery.md")
            .is_file());
        assert!(
            other_skill.join("SKILL.md").is_file(),
            "other skill preserved"
        );

        // 幂等：第二次不产生新备份、不重复写。
        let backups_before = std::fs::read_dir(backups_dir(&data)).unwrap().count();
        let again = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "codex", false))
            .unwrap();
        assert_eq!(again.action, "already_configured");
        assert!(!again.mcp_changed && !again.skill_changed);
        assert!(again.backup_paths.is_empty());
        assert_eq!(
            std::fs::read_dir(backups_dir(&data)).unwrap().count(),
            backups_before
        );

        // verify
        let verification = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(verify_host(&home, &data, &serve, "codex"))
            .unwrap();
        assert!(verification.ok, "{verification:?}");
        assert!(verification.gateway_entry_matches && verification.skill_matches_release);

        // remove：只移除我们的条目与 skill。
        let removed = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(remove_host(&home, &data, &serve, "codex", false))
            .unwrap();
        assert_eq!(removed.action, "removed");
        let config = std::fs::read_to_string(codex_dir.join("config.toml")).unwrap();
        assert!(config.contains("[mcp_servers.other]"));
        assert!(!config.contains("muxlayer"));
        assert!(config.contains("model = \"gpt-test\""));
        assert!(!home.join(".codex/skills/agent-delegate").exists());
        assert!(other_skill.join("SKILL.md").is_file());
        std::env::remove_var("AGENTGATE_CODEX_BIN");
    }

    #[test]
    #[serial(env)]
    fn codeleveler_uses_toml_array_installs_trusted_skill_and_verifies_live() {
        let base = tempfile::tempdir().unwrap();
        let serve = base.path().join("agentgate-serve");
        let (home, data) = setup_env(base.path(), &serve);
        let host_bin = fake_leveler_bin(base.path(), "fake-leveler");
        std::env::set_var("AGENTGATE_LEVELER_BIN", &host_bin);
        let previous_leveler_home = std::env::var_os("LEVELER_HOME");
        std::env::remove_var("LEVELER_HOME");
        let leveler_dir = home.join(".leveler");
        std::fs::create_dir_all(&leveler_dir).unwrap();
        std::fs::write(
            leveler_dir.join("config.toml"),
            "theme = \"dark\"\n\n[[mcp_servers]]\nname = \"other\"\ncommand = \"/opt/other\"\nargs = [\"serve\"]\n",
        )
        .unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();

        let outcome = runtime
            .block_on(setup_host(&home, &data, &serve, "codeleveler", false))
            .unwrap();
        assert_eq!(outcome.action, "configured");
        assert_eq!(outcome.mcp_state, "configured");
        assert_eq!(outcome.skill_state, "installed");
        assert!(outcome.mcp_changed && outcome.skill_changed);
        assert!(outcome.skill_trusted, "{outcome:?}");
        assert_eq!(outcome.verification_state, "verified", "{outcome:?}");
        assert!(outcome.mcp_tools_verified);
        assert_eq!(outcome.skill_loadable, Some(true));
        let config = std::fs::read_to_string(leveler_dir.join("config.toml")).unwrap();
        assert!(config.contains("theme = \"dark\""));
        assert!(config.contains("name = \"other\""));
        assert!(config.contains("name = \"muxlayer\""));
        assert!(config.contains("mcp-agent"));
        assert!(leveler_dir.join("skills/agent-delegate/SKILL.md").is_file());
        assert!(leveler_dir
            .join("trusted-leveler_skills_agent-delegate")
            .is_file());

        let verification = runtime
            .block_on(verify_host(&home, &data, &serve, "codeleveler"))
            .unwrap();
        assert!(verification.ok, "{verification:?}");
        assert_eq!(verification.verification_state, "verified");
        assert!(verification.mcp_configured && verification.gateway_entry_matches);
        assert!(verification.mcp_tools_verified);
        assert_eq!(verification.skill_loadable, Some(true));

        let again = runtime
            .block_on(setup_host(&home, &data, &serve, "codeleveler", false))
            .unwrap();
        assert_eq!(again.action, "already_configured");
        assert!(again.verification_state == "verified", "{again:?}");

        let removed = runtime
            .block_on(remove_host(&home, &data, &serve, "codeleveler", false))
            .unwrap();
        assert_eq!(removed.action, "removed");
        let config = std::fs::read_to_string(leveler_dir.join("config.toml")).unwrap();
        assert!(config.contains("theme = \"dark\""));
        assert!(config.contains("name = \"other\""));
        assert!(!config.contains("muxlayer"));
        assert!(!leveler_dir.join("skills/agent-delegate").exists());
        assert!(!leveler_dir
            .join("trusted-leveler_skills_agent-delegate")
            .is_file());
        std::env::remove_var("AGENTGATE_LEVELER_BIN");
        if let Some(value) = previous_leveler_home {
            std::env::set_var("LEVELER_HOME", value);
        }
    }

    #[test]
    #[serial(env)]
    fn claude_json_config_preserves_unrelated_keys_and_handles_conflict() {
        let base = tempfile::tempdir().unwrap();
        let serve = base.path().join("agentgate-serve");
        let (home, data) = setup_env(base.path(), &serve);
        let host_bin = fake_host_bin(base.path(), "fake-claude", "2.1.358 (Claude Code)");
        std::env::set_var("AGENTGATE_CLAUDE_BIN", &host_bin);
        let claude_json = home.join(".claude.json");
        std::fs::write(
            &claude_json,
            serde_json::to_string_pretty(&serde_json::json!({
                "oauthAccount": {"email": "test@example.com"},
                "mcpServers": {"github": {"command": "github-mcp", "args": ["stdio"]}}
            }))
            .unwrap(),
        )
        .unwrap();
        let outcome = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "claude-code", false))
            .unwrap();
        assert_eq!(outcome.action, "configured");
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&claude_json).unwrap()).unwrap();
        assert_eq!(value["oauthAccount"]["email"], "test@example.com");
        assert_eq!(value["mcpServers"]["github"]["command"], "github-mcp");
        assert_eq!(value["mcpServers"]["muxlayer"]["args"][0], "mcp-agent");

        // 用户手动改了 muxlayer entry → conflict；repair 才能覆盖（并先备份）。
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&claude_json).unwrap()).unwrap();
        value["mcpServers"]["muxlayer"]["command"] = serde_json::json!("/custom/other");
        std::fs::write(&claude_json, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        let err = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "claude-code", false))
            .unwrap_err();
        assert_eq!(err.code, codes::AGENT_GATEWAY_MCP_CONFLICT);
        let repaired = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "claude-code", true))
            .unwrap();
        assert_eq!(repaired.action, "repaired");
        assert!(!repaired.backup_paths.is_empty());

        // 用户修改 skill 后移除必须保留（除非 force）。
        std::fs::write(
            home.join(".claude/skills/agent-delegate/SKILL.md"),
            "---\nname: agent-delegate\ndescription: user edited\n---\nmy custom\n",
        )
        .unwrap();
        let kept = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(remove_host(&home, &data, &serve, "claude-code", false))
            .unwrap();
        assert_eq!(kept.skill_state, "modified");
        assert!(home
            .join(".claude/skills/agent-delegate/SKILL.md")
            .is_file());
        let forced = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(remove_host(&home, &data, &serve, "claude-code", true))
            .unwrap();
        assert!(forced.skill_changed);
        assert!(!home.join(".claude/skills/agent-delegate").exists());
        assert!(!forced.backup_paths.is_empty());
        std::env::remove_var("AGENTGATE_CLAUDE_BIN");
    }

    #[test]
    #[serial(env)]
    fn pi_mcp_json_and_skill_install_update_and_verify() {
        let base = tempfile::tempdir().unwrap();
        let serve = base.path().join("agentgate-serve");
        let (home, data) = setup_env(base.path(), &serve);
        let host_bin = fake_host_bin(base.path(), "fake-pi", "1.5.0");
        std::env::set_var("AGENTGATE_PI_BIN", &host_bin);
        let pi_dir = home.join(".pi/agent");
        std::fs::create_dir_all(&pi_dir).unwrap();
        std::fs::write(
            pi_dir.join("mcp.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "mcpServers": {"existing": {"command": "x", "args": []}}
            }))
            .unwrap(),
        )
        .unwrap();
        let outcome = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "pi", false))
            .unwrap();
        assert_eq!(outcome.action, "configured");
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(pi_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert_eq!(
            value["mcpServers"]["existing"]["command"],
            serde_json::json!("x")
        );
        assert_eq!(
            value["mcpServers"]["muxlayer"]["command"],
            serde_json::json!(serve.to_string_lossy().to_string())
        );
        assert!(home
            .join(".pi/agent/skills/agent-delegate/SKILL.md")
            .is_file());

        // 模拟旧版本 skill（与当前 release 不同但等于 managed 记录）→ update。
        let mut managed = load_managed(&data);
        let doc =
            std::fs::read_to_string(home.join(".pi/agent/skills/agent-delegate/SKILL.md")).unwrap();
        let old_hash = sha256_hex(b"old");
        std::fs::write(home.join(".pi/agent/skills/agent-delegate/SKILL.md"), "old").unwrap();
        let host = managed.hosts.get_mut("pi").unwrap();
        host.skill_version = Some("0.9.0".into());
        host.skill_files.insert("SKILL.md".into(), old_hash);
        // references 文件仍与 release 相同：保留它们的 hash，使 current == managed。
        for (rel, hash) in release_hashes().into_iter() {
            if rel != "SKILL.md" {
                host.skill_files.insert(rel, hash);
            }
        }
        save_managed(&data, &managed).unwrap();
        let updated = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &serve, "pi", false))
            .unwrap();
        assert_eq!(updated.action, "updated");
        assert!(updated.skill_changed);
        assert_eq!(
            std::fs::read_to_string(home.join(".pi/agent/skills/agent-delegate/SKILL.md")).unwrap(),
            SKILL_MD
        );
        let _ = doc;

        // 路径变更（MuxLayer 升级/移动）→ stale，setup 更新并备份。
        let new_serve = base.path().join("new-agentgate-serve");
        std::fs::write(&new_serve, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new_serve, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let statuses = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(host_statuses(&home, &data, &new_serve));
        let pi = statuses.iter().find(|s| s.host_id == "pi").unwrap();
        assert_eq!(pi.mcp_state, "stale");
        assert!(pi.can_setup && pi.installed);
        let moved = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(setup_host(&home, &data, &new_serve, "pi", false))
            .unwrap();
        assert_eq!(moved.action, "updated");
        assert!(moved.mcp_changed);
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(pi_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert_eq!(
            value["mcpServers"]["muxlayer"]["command"],
            serde_json::json!(new_serve.to_string_lossy().to_string())
        );
        std::env::remove_var("AGENTGATE_PI_BIN");
    }

    #[test]
    #[serial(env)]
    fn verify_persists_verified_state_even_without_managed_state_entry() {
        let base = tempfile::tempdir().unwrap();
        let serve = base.path().join("agentgate-serve");
        let (home, data) = setup_env(base.path(), &serve);
        let host_bin = fake_leveler_bin(base.path(), "fake-leveler-verify");
        std::env::set_var("AGENTGATE_LEVELER_BIN", &host_bin);
        let previous_leveler_home = std::env::var_os("LEVELER_HOME");
        std::env::remove_var("LEVELER_HOME");
        let leveler_dir = home.join(".leveler");
        std::fs::create_dir_all(&leveler_dir).unwrap();
        std::fs::write(leveler_dir.join("config.toml"), "theme = \"dark\"\n").unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(setup_host(&home, &data, &serve, "codeleveler", false))
            .unwrap();
        // Simulate a manually configured host / lost managed-state file.
        std::fs::remove_file(managed_path(&data)).unwrap();
        let verification = runtime
            .block_on(verify_host(&home, &data, &serve, "codeleveler"))
            .unwrap();
        assert!(verification.ok, "{verification:?}");
        assert_eq!(verification.verification_state, "verified");
        let statuses = runtime.block_on(host_statuses(&home, &data, &serve));
        let codeleveler = statuses
            .iter()
            .find(|status| status.host_id == "codeleveler")
            .unwrap();
        assert_eq!(codeleveler.verification_state, "verified");
        assert!(codeleveler.mcp_tools_verified);
        std::env::remove_var("AGENTGATE_LEVELER_BIN");
        if let Some(value) = previous_leveler_home {
            std::env::set_var("LEVELER_HOME", value);
        }
    }

    #[test]
    fn mcp_entry_comparison_normalizes_env_cwd_headers_and_extra_fields() {
        let base = desired_server(Path::new("/opt/bin/agentgate-serve"));
        assert!(entry_matches(&base, &base.command, &base.args));
        // JSON parser must capture env / cwd / headers / extra fields instead of ignoring them.
        let json_entry = serde_json::json!({
            "command": "/opt/bin/agentgate-serve",
            "args": ["mcp-agent"],
            "env": {"FOO": "bar"},
            "cwd": "/tmp",
            "headers": {"X-Test": "1"},
            "timeout": 30
        });
        let parsed = server_entry_from_json(&json_entry);
        assert_eq!(parsed.env.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(parsed.cwd.as_deref(), Some("/tmp"));
        assert_eq!(parsed.headers.get("X-Test").map(String::as_str), Some("1"));
        assert!(parsed.extra_fields.contains(&"timeout".to_string()));
        assert!(!entry_matches(&parsed, &base.command, &base.args));
        // A disabled entry is not "configured".
        let disabled = server_entry_from_json(&serde_json::json!({
            "command": "/opt/bin/agentgate-serve",
            "args": ["mcp-agent"],
            "enabled": false
        }));
        assert!(!entry_matches(&disabled, &base.command, &base.args));
        // TOML parser (CodeLeveler) captures env/cwd instead of treating the entry as clean.
        let doc: toml_edit::DocumentMut = r#"
[[mcp_servers]]
name = "muxlayer"
command = "/opt/bin/agentgate-serve"
args = ["mcp-agent"]
env = { FOO = "bar" }
cwd = "/tmp"
"#
        .parse()
        .unwrap();
        let table = codeleveler_tables(&doc).unwrap().iter().next().unwrap();
        let parsed_toml = server_entry_from_toml(table);
        assert_eq!(parsed_toml.env.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(parsed_toml.cwd.as_deref(), Some("/tmp"));
        assert!(!entry_matches(&parsed_toml, &base.command, &base.args));
        let host_entry = server_entry_from_json(&serde_json::json!({
            "command": "/opt/bin/agentgate-serve",
            "args": ["mcp-agent"]
        }));
        assert!(entry_matches(&host_entry, &base.command, &base.args));
    }
}
