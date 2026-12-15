//! MCP 跨客户端总览与写入。
//!
//! 同名不等于同一个:是否一致看 transport / command / args / url / headers / env 等实际
//! 内容。写入分两步 —— 先逐客户端算出差异给用户看,再带着指纹执行;每个客户端独立
//! 备份、独立成败,一个失败不影响其余,也不会被说成成功。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::errors::{codes, AppError};
use crate::storage::apply_history::{ClientSnapshot, SnapshotFile};
use crate::storage::db::DbPool;
use crate::tools::client_change::with_snapshot_backup;
use crate::tools::client_files::SECRET_FILE_MODE;
use crate::tools::client_registry::ClientId;
use crate::tools::config_diff::{self, ConfigFormat, KeyChange};
use crate::tools::config_plan::{ChangePlan, PlannedFile};
use crate::tools::mcp::{McpEnvInput, McpExport};
use crate::tools::mcp_store::{
    supports_cwd, supports_enabled, McpConfigFile, McpScope, McpTransport, ServerConfig,
    MCP_CLIENTS,
};
use crate::tools::secret_mask;

/// `snapshot.files[].section` 的取值:快照只含文件里的 MCP 部分。
pub const MCP_SECTION: &str = "mcp";
/// Claude Code 随时在改写 `~/.claude.json`;MCP 部分没变时换新内容重试这么多次。
const MAX_WRITE_ATTEMPTS: usize = 3;

// ── 总览 ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpMaskedValue {
    pub key: String,
    /// 已脱敏;编辑时原样传回表示保留原值。
    pub value: String,
    pub is_secret: bool,
}

/// 一个 server 在某个客户端某个作用域里的取值。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpCell {
    pub client: ClientId,
    pub scope: McpScope,
    pub transport: McpTransport,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub url: Option<String>,
    pub headers: Vec<McpMaskedValue>,
    pub env: Vec<McpMaskedValue>,
    pub is_enabled: bool,
    /// 该客户端特有、不参与比较的字段名。
    pub extra_fields: Vec<String>,
    /// 同一行里编号相同的格子配置完全相同。
    pub variant: u32,
    /// 这份配置里能确定的问题的编号,如 `command_not_found`。
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpRow {
    pub name: String,
    pub cells: Vec<McpCell>,
    /// 出现的地方配置都相同(不代表每个客户端都有,见 `missing_clients`)。
    pub is_consistent: bool,
    /// 各处取值不同的字段,如 `url`、`env.TOKEN`。
    pub differing_fields: Vec<String>,
    /// 能读但没有这个 server 的客户端;读取失败的客户端不在其中。
    pub missing_clients: Vec<ClientId>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpClientColumn {
    pub client: ClientId,
    pub display_name: String,
    pub config_path: String,
    pub config_exists: bool,
    pub supports_project_scope: bool,
    pub supports_enabled: bool,
    /// 读不出来时,这个客户端有没有某个 server 是未知的。
    pub read_error: Option<AppError>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpMatrix {
    pub clients: Vec<McpClientColumn>,
    pub servers: Vec<McpRow>,
}

pub fn matrix() -> Result<McpMatrix, AppError> {
    Ok(matrix_at(&crate::fsutil::home_dir()?))
}

fn matrix_at(home: &Path) -> McpMatrix {
    let mut clients = Vec::new();
    let mut rows: BTreeMap<String, Vec<(ClientId, McpScope, ServerConfig)>> = BTreeMap::new();
    for client in MCP_CLIENTS {
        let loaded = McpConfigFile::open(home, client)
            .and_then(|file| Ok((file.original.is_some(), file.servers()?)));
        let (config_exists, read_error) = match loaded {
            Ok((exists, servers)) => {
                for (scope, name, config) in servers {
                    rows.entry(name).or_default().push((client, scope, config));
                }
                (exists, None)
            }
            Err(error) => (true, Some(error)),
        };
        clients.push(McpClientColumn {
            client,
            display_name: client.display_name().to_string(),
            config_path: crate::tools::mcp_store::config_path(home, client)
                .to_string_lossy()
                .to_string(),
            config_exists,
            supports_project_scope: client == ClientId::ClaudeCode,
            supports_enabled: supports_enabled(client),
            read_error,
        });
    }
    let servers = rows
        .into_iter()
        .map(|(name, found)| row(name, &found, &clients))
        .collect();
    McpMatrix { clients, servers }
}

fn row(
    name: String,
    found: &[(ClientId, McpScope, ServerConfig)],
    clients: &[McpClientColumn],
) -> McpRow {
    let mut variants: Vec<&ServerConfig> = Vec::new();
    let mut differing = std::collections::BTreeSet::new();
    let mut cells = Vec::new();
    for (client, scope, config) in found {
        let known = variants
            .iter()
            .position(|variant| variant.differing_fields(config).is_empty());
        let variant = known.unwrap_or_else(|| {
            for other in &variants {
                differing.extend(other.differing_fields(config));
            }
            variants.push(config);
            variants.len() - 1
        });
        cells.push(cell(*client, scope.clone(), &name, config, variant as u32));
    }
    McpRow {
        is_consistent: variants.len() == 1,
        differing_fields: differing.into_iter().collect(),
        missing_clients: clients
            .iter()
            .filter(|column| column.read_error.is_none())
            .map(|column| column.client)
            .filter(|client| found.iter().all(|(c, ..)| c != client))
            .collect(),
        name,
        cells,
    }
}

fn cell(
    client: ClientId,
    scope: McpScope,
    name: &str,
    config: &ServerConfig,
    variant: u32,
) -> McpCell {
    McpCell {
        client,
        scope,
        transport: config.transport,
        command: secret_mask::display("", &config.command),
        args: secret_mask::mask_args(&config.args),
        cwd: config.cwd.clone(),
        url: config.url.as_deref().map(secret_mask::mask_url),
        headers: masked_values(&config.headers),
        env: masked_values(&config.env),
        is_enabled: config.is_enabled,
        extra_fields: config.extra_fields.clone(),
        variant,
        issues: crate::tools::mcp::certain_issue_codes(name, config),
    }
}

fn masked_values(values: &BTreeMap<String, String>) -> Vec<McpMaskedValue> {
    values
        .iter()
        .map(|(key, value)| {
            let shown = secret_mask::display(key, value);
            McpMaskedValue {
                key: key.clone(),
                is_secret: shown != *value,
                value: shown,
            }
        })
        .collect()
}

// ── 写入请求 ───────────────────────────────────────────────────

/// 编辑内容。`None` 的字段保持原样;headers / env 给出时是完整列表(没列出的键会删掉),
/// 其中留空或脱敏的值保留原密钥。
#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
pub struct McpServerDraft {
    #[serde(default)]
    pub transport: Option<McpTransport>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    /// 空字符串 = 清除。
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: Option<Vec<McpEnvInput>>,
    #[serde(default)]
    pub env: Option<Vec<McpEnvInput>>,
    #[serde(default)]
    pub is_enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, specta::Type)]
pub struct McpLocation {
    pub client: ClientId,
    pub scope: McpScope,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpChangeRequest {
    /// 新增或编辑。
    Upsert {
        location: McpLocation,
        name: String,
        draft: McpServerDraft,
    },
    Rename {
        location: McpLocation,
        name: String,
        new_name: String,
        #[serde(default)]
        draft: McpServerDraft,
    },
    Delete {
        location: McpLocation,
        name: String,
    },
    /// 把源位置的 server 原样复制到每个目标(目标同名的会变成和源一致)。
    Sync {
        source: McpLocation,
        name: String,
        targets: Vec<McpLocation>,
    },
    /// 导入导出文件。同名 server 已有的 env / headers 不会被清空。
    Import {
        payload: String,
        /// 空 = 按导出文件里记录的客户端。
        #[serde(default)]
        targets: Vec<ClientId>,
    },
}

/// 写入时需要用户知道的事。
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpNotice {
    /// 源里有、但目标客户端没有对应写法的字段,不会带过去。
    FieldNotCopied { server: String, field: String },
    /// 导出文件里没有这个密钥的值,目标也没有旧值,需要手动补上。
    SecretMissing { server: String, key: String },
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpTargetPreview {
    pub client: ClientId,
    pub config_path: String,
    /// MCP 部分的键级差异(已脱敏)。
    pub changes: Vec<KeyChange>,
    pub notices: Vec<McpNotice>,
    /// 执行时原样传回;算不出来(见 `error`)时为空。
    pub fingerprint: Option<String>,
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct McpExpectedTarget {
    pub client: ClientId,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpTargetOutcome {
    /// 已写入;恢复 `undo_history_id` 可撤销。
    Written {
        undo_history_id: String,
    },
    /// 已经是目标状态,没有写文件。
    Unchanged,
    Failed {
        error: AppError,
    },
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct McpTargetResult {
    pub client: ClientId,
    pub outcome: McpTargetOutcome,
}

// ── 计划 ───────────────────────────────────────────────────────

/// 对一个客户端文件要做的事。
enum Step {
    Set {
        scope: McpScope,
        name: String,
        config: Incoming,
    },
    Rename {
        scope: McpScope,
        name: String,
        new_name: String,
        draft: McpServerDraft,
    },
    Delete {
        scope: McpScope,
        name: String,
    },
}

enum Incoming {
    Draft(McpServerDraft),
    Copy {
        from: ClientId,
        config: ServerConfig,
    },
    /// 合并:没提到的 env / headers 保留。
    Merge {
        draft: McpServerDraft,
        missing_secrets: Vec<String>,
    },
}

struct PlannedTarget {
    file: McpConfigFile,
    before_section: serde_json::Value,
    before_text: String,
    notices: Vec<McpNotice>,
}

impl PlannedTarget {
    fn fingerprint(&self) -> String {
        let after = self.file.section().to_string();
        let before = self.before_section.to_string();
        let mut hasher = Sha256::new();
        for part in [self.file.client.as_str(), &before, &after] {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part.as_bytes());
        }
        format!("{:x}", hasher.finalize())
    }

    fn has_changes(&self) -> bool {
        self.before_section != self.file.section()
    }

    fn preview_changes(&self) -> Vec<KeyChange> {
        config_diff::key_changes(
            ConfigFormat::Json,
            Some(&self.before_section.to_string()),
            Some(&self.file.section().to_string()),
        )
        .unwrap_or_default()
    }
}

/// 把请求拆成每个客户端要做的步骤;请求本身不合法才返回错误。
fn steps_by_client(
    home: &Path,
    request: &McpChangeRequest,
) -> Result<Vec<(ClientId, Vec<Step>)>, AppError> {
    match request {
        McpChangeRequest::Upsert {
            location,
            name,
            draft,
        } => Ok(vec![(
            location.client,
            vec![Step::Set {
                scope: location.scope.clone(),
                name: name.clone(),
                config: Incoming::Draft(draft.clone()),
            }],
        )]),
        McpChangeRequest::Rename {
            location,
            name,
            new_name,
            draft,
        } => Ok(vec![(
            location.client,
            vec![Step::Rename {
                scope: location.scope.clone(),
                name: name.clone(),
                new_name: new_name.clone(),
                draft: draft.clone(),
            }],
        )]),
        McpChangeRequest::Delete { location, name } => Ok(vec![(
            location.client,
            vec![Step::Delete {
                scope: location.scope.clone(),
                name: name.clone(),
            }],
        )]),
        McpChangeRequest::Sync {
            source,
            name,
            targets,
        } => sync_steps(home, source, name, targets),
        McpChangeRequest::Import { payload, targets } => import_steps(payload, targets),
    }
}

fn push_step(steps: &mut Vec<(ClientId, Vec<Step>)>, client: ClientId, step: Step) {
    match steps.iter_mut().find(|(c, _)| *c == client) {
        Some((_, list)) => list.push(step),
        None => steps.push((client, vec![step])),
    }
}

fn sync_steps(
    home: &Path,
    source: &McpLocation,
    name: &str,
    targets: &[McpLocation],
) -> Result<Vec<(ClientId, Vec<Step>)>, AppError> {
    if name.trim().is_empty() {
        return Err(AppError::validation("MCP server name is required"));
    }
    if targets.is_empty() {
        return Err(AppError::validation(
            "Select at least one target MCP client",
        ));
    }
    let config = McpConfigFile::open(home, source.client)?.require(&source.scope, name)?;
    let mut steps = Vec::new();
    for target in targets.iter().filter(|target| *target != source) {
        push_step(
            &mut steps,
            target.client,
            Step::Set {
                scope: target.scope.clone(),
                name: name.to_string(),
                config: Incoming::Copy {
                    from: source.client,
                    config: config.clone(),
                },
            },
        );
    }
    Ok(steps)
}

fn import_steps(
    payload: &str,
    targets: &[ClientId],
) -> Result<Vec<(ClientId, Vec<Step>)>, AppError> {
    let export: McpExport = serde_json::from_str(payload)
        .map_err(|e| AppError::validation(format!("Invalid MCP export JSON: {e}")))?;
    if export.version != 1 {
        return Err(AppError::validation("Unsupported MCP export version"));
    }
    let mut steps = Vec::new();
    for server in export.servers {
        let clients = if targets.is_empty() {
            server
                .clients
                .iter()
                .map(|id| crate::tools::mcp_store::parse_client(id))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            targets.to_vec()
        };
        if clients.is_empty() {
            return Err(AppError::validation(
                "Select at least one target MCP client",
            ));
        }
        let mut done = Vec::new();
        for client in clients {
            if done.contains(&client) {
                continue;
            }
            done.push(client);
            push_step(
                &mut steps,
                client,
                Step::Set {
                    scope: McpScope::User,
                    name: server.name.clone(),
                    config: server.to_incoming(),
                },
            );
        }
    }
    Ok(steps)
}

impl crate::tools::mcp::McpExportServer {
    fn to_incoming(&self) -> Incoming {
        let values = |items: &[crate::tools::mcp::McpExportEnv]| {
            items
                .iter()
                .map(|item| McpEnvInput {
                    key: item.key.clone(),
                    value: item.value.clone().unwrap_or_default(),
                })
                .collect::<Vec<_>>()
        };
        let missing_secrets = self
            .env
            .iter()
            .chain(&self.headers)
            .filter(|item| item.value.is_none() && item.has_value)
            .map(|item| item.key.clone())
            .collect();
        let is_remote = self.url.is_some();
        Incoming::Merge {
            draft: McpServerDraft {
                transport: Some(self.transport.unwrap_or(if is_remote {
                    McpTransport::Http
                } else {
                    McpTransport::Stdio
                })),
                command: (!is_remote).then(|| self.command.clone()),
                args: (!is_remote).then(|| self.args.clone()),
                cwd: self.cwd.clone(),
                is_enabled: self.is_enabled,
                url: self.url.clone(),
                headers: Some(values(&self.headers)),
                env: Some(values(&self.env)),
            },
            missing_secrets,
        }
    }
}

fn plan_target(home: &Path, client: ClientId, steps: &[Step]) -> Result<PlannedTarget, AppError> {
    if !client.supports_mcp() {
        return Err(AppError::validation(format!(
            "{} has no MCP configuration",
            client.display_name()
        )));
    }
    let mut file = McpConfigFile::open(home, client)?;
    let before_section = file.section();
    let before_text = file.section_text();
    let mut notices = Vec::new();
    for step in steps {
        apply_step(&mut file, step, &mut notices)?;
    }
    Ok(PlannedTarget {
        file,
        before_section,
        before_text,
        notices,
    })
}

fn apply_step(
    file: &mut McpConfigFile,
    step: &Step,
    notices: &mut Vec<McpNotice>,
) -> Result<(), AppError> {
    let client = file.client;
    match step {
        Step::Delete { scope, name } => file.remove(scope, name).map(|_| ()),
        Step::Rename {
            scope,
            name,
            new_name,
            draft,
        } => {
            let new_name = new_name.trim();
            validate_name(client, new_name)?;
            let old = file.require(scope, name)?;
            if name != new_name {
                file.rename(scope, name, new_name)?;
            }
            let config = merge_draft(draft, Some(&old))?;
            validate_config(client, &config)?;
            file.set(scope, new_name, &config)
        }
        Step::Set {
            scope,
            name,
            config,
        } => {
            validate_name(client, name)?;
            let old = file.get(scope, name)?;
            let next = match config {
                Incoming::Draft(draft) => merge_draft(draft, old.as_ref())?,
                Incoming::Copy { from, config } => {
                    notices.extend(not_copied(*from, client, name, config));
                    copied(*from, client, config, old.as_ref())
                }
                Incoming::Merge {
                    draft,
                    missing_secrets,
                } => merge_import(name, draft, missing_secrets, old.as_ref(), notices)?,
            };
            validate_config(client, &next)?;
            file.set(scope, name, &next)
        }
    }
}

fn copied(
    from: ClientId,
    to: ClientId,
    source: &ServerConfig,
    old: Option<&ServerConfig>,
) -> ServerConfig {
    ServerConfig {
        // 源客户端没有启用开关时,不改变目标原来的开关。
        is_enabled: if supports_enabled(from) {
            source.is_enabled
        } else {
            old.is_none_or(|old| old.is_enabled)
        },
        cwd: source.cwd.clone().filter(|_| supports_cwd(to)),
        ..source.clone()
    }
}

fn not_copied(from: ClientId, to: ClientId, name: &str, source: &ServerConfig) -> Vec<McpNotice> {
    if from == to {
        return Vec::new();
    }
    let mut fields = source.extra_fields.clone();
    if source.cwd.is_some() && !supports_cwd(to) {
        fields.push("cwd".into());
    }
    if !source.is_enabled && !supports_enabled(to) {
        fields.push("enabled".into());
    }
    fields
        .into_iter()
        .map(|field| McpNotice::FieldNotCopied {
            server: name.to_string(),
            field,
        })
        .collect()
}

fn merge_import(
    name: &str,
    draft: &McpServerDraft,
    missing_secrets: &[String],
    old: Option<&ServerConfig>,
    notices: &mut Vec<McpNotice>,
) -> Result<ServerConfig, AppError> {
    let mut next = merge_draft(draft, old)?;
    let is_absent = |key: &String| {
        !next.env.get(key).is_some_and(|v| !v.is_empty())
            && !next.headers.get(key).is_some_and(|v| !v.is_empty())
    };
    let absent: Vec<String> = missing_secrets
        .iter()
        .filter(|k| is_absent(k))
        .cloned()
        .collect();
    for key in absent {
        // 不写空值进去:空的 TOKEN 比没有更难排查。
        next.env.remove(&key);
        next.headers.remove(&key);
        notices.push(McpNotice::SecretMissing {
            server: name.to_string(),
            key,
        });
    }
    if let Some(old) = old {
        for (key, value) in &old.env {
            next.env.entry(key.clone()).or_insert_with(|| value.clone());
        }
        // 换成另一种连接方式后,旧的请求头没有意义。
        if old.transport == next.transport {
            for (key, value) in &old.headers {
                next.headers
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    Ok(next)
}

/// 把编辑内容合到原配置上;脱敏占位符一律换回原值,换不回来就报错。
fn merge_draft(
    draft: &McpServerDraft,
    old: Option<&ServerConfig>,
) -> Result<ServerConfig, AppError> {
    let old_or_empty = old.cloned().unwrap_or(ServerConfig {
        transport: McpTransport::Unknown,
        command: String::new(),
        args: Vec::new(),
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        env: BTreeMap::new(),
        is_enabled: true,
        extra_fields: Vec::new(),
    });
    let restore = |field: &str, given: &str, stored: Option<&str>, masked: Option<String>| {
        if !secret_mask::is_placeholder(given) {
            return Ok(given.to_string());
        }
        match (stored, masked) {
            (Some(stored), Some(masked)) if masked == given => Ok(stored.to_string()),
            _ => Err(placeholder_error(field)),
        }
    };
    let command = match &draft.command {
        Some(command) => restore(
            "command",
            command.trim(),
            Some(&old_or_empty.command),
            Some(secret_mask::display("", &old_or_empty.command)),
        )?,
        None => old_or_empty.command.clone(),
    };
    let args = match &draft.args {
        Some(args) => restore_args(args, &old_or_empty.args)?,
        None => old_or_empty.args.clone(),
    };
    let url = match draft.url.as_deref().map(str::trim) {
        Some("") => None,
        Some(url) => Some(restore(
            "url",
            url,
            old_or_empty.url.as_deref(),
            old_or_empty.url.as_deref().map(secret_mask::mask_url),
        )?),
        None => old_or_empty.url.clone(),
    };
    let transport = draft.transport.unwrap_or(match old_or_empty.transport {
        McpTransport::Unknown if url.is_some() => McpTransport::Http,
        McpTransport::Unknown => McpTransport::Stdio,
        known => known,
    });
    let is_remote = matches!(transport, McpTransport::Http | McpTransport::Sse);
    let headers = restore_values(draft.headers.as_deref(), &old_or_empty.headers, "headers")?;
    Ok(ServerConfig {
        transport,
        command: if is_remote { String::new() } else { command },
        args: if is_remote { Vec::new() } else { args },
        cwd: match draft.cwd.as_deref().map(str::trim) {
            Some("") => None,
            Some(cwd) => Some(cwd.to_string()),
            None => old_or_empty.cwd,
        },
        url: url.filter(|_| is_remote),
        headers: if is_remote { headers } else { BTreeMap::new() },
        env: restore_values(draft.env.as_deref(), &old_or_empty.env, "env")?,
        is_enabled: draft.is_enabled.unwrap_or(old_or_empty.is_enabled),
        extra_fields: old_or_empty.extra_fields,
    })
}

fn placeholder_error(field: &str) -> AppError {
    AppError::new(
        codes::MCP_SECRET_PLACEHOLDER,
        format!("{field} contains a masked value that matches no stored secret"),
    )
    .with_suggestion("Enter the real value for this field")
}

fn restore_args(given: &[String], old: &[String]) -> Result<Vec<String>, AppError> {
    let masked = secret_mask::mask_args(old);
    given
        .iter()
        .enumerate()
        .map(|(index, arg)| {
            if !secret_mask::is_placeholder(arg) {
                return Ok(arg.clone());
            }
            // 先看同一位置;参数被增删过时,掩码唯一对应一个旧值才敢还原。
            if masked.get(index) == Some(arg) {
                return Ok(old[index].clone());
            }
            let mut matches = masked.iter().zip(old).filter(|(m, _)| *m == arg);
            match (matches.next(), matches.next()) {
                (Some((_, original)), None) => Ok(original.clone()),
                _ => Err(placeholder_error("args")),
            }
        })
        .collect()
}

fn restore_values(
    given: Option<&[McpEnvInput]>,
    old: &BTreeMap<String, String>,
    field: &str,
) -> Result<BTreeMap<String, String>, AppError> {
    let Some(given) = given else {
        return Ok(old.clone());
    };
    let mut out = BTreeMap::new();
    for item in given {
        let key = item.key.trim();
        let stored = old.get(key);
        let value = if item.value.is_empty() {
            stored.cloned().unwrap_or_default()
        } else if secret_mask::is_placeholder(&item.value) {
            stored
                .cloned()
                .ok_or_else(|| placeholder_error(&format!("{field}.{key}")))?
        } else {
            item.value.clone()
        };
        out.insert(key.to_string(), value);
    }
    Ok(out)
}

/// Codex 的名字会成为 TOML 表名,CLI 本身也只接受这些字符;其它客户端是 JSON 键。
fn validate_name(client: ClientId, name: &str) -> Result<(), AppError> {
    if name.trim().is_empty() {
        return Err(AppError::validation("MCP server name is required"));
    }
    if name.chars().any(char::is_control) {
        return Err(AppError::validation(
            "MCP server name must not contain control characters",
        ));
    }
    let is_bare = name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if client == ClientId::Codex && !is_bare {
        return Err(AppError::validation(
            "Codex MCP server names may only contain letters, digits, '_' and '-' (max 64)",
        ));
    }
    Ok(())
}

fn validate_config(client: ClientId, config: &ServerConfig) -> Result<(), AppError> {
    match config.transport {
        McpTransport::Stdio if config.command.trim().is_empty() => {
            return Err(AppError::validation("MCP server command is required"));
        }
        McpTransport::Http | McpTransport::Sse => validate_url(config.url.as_deref())?,
        McpTransport::Unknown => {
            return Err(AppError::validation(
                "MCP server needs either a command or a URL",
            ));
        }
        McpTransport::Stdio => {}
    }
    if config.transport == McpTransport::Sse && client == ClientId::Codex {
        return Err(AppError::new(
            codes::MCP_UNSUPPORTED_TRANSPORT,
            "Codex does not support SSE MCP servers",
        ));
    }
    let is_bad_key = |key: &&String| {
        key.trim().is_empty() || key.contains('=') || key.chars().any(char::is_control)
    };
    if config
        .env
        .keys()
        .chain(config.headers.keys())
        .any(|key| is_bad_key(&key))
    {
        return Err(AppError::validation(
            "MCP env and header names must be non-empty and must not contain '='",
        ));
    }
    Ok(())
}

pub fn validate_url(url: Option<&str>) -> Result<(), AppError> {
    let is_valid = url
        .and_then(|url| reqwest::Url::parse(url).ok())
        .is_some_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
    if is_valid {
        Ok(())
    } else {
        Err(AppError::validation(
            "MCP server URL must be a valid http(s) address",
        ))
    }
}

// ── 预览与执行 ─────────────────────────────────────────────────

pub fn preview(request: &McpChangeRequest) -> Result<Vec<McpTargetPreview>, AppError> {
    let _config_lock = crate::fsutil::lock_client_configs();
    preview_at(&crate::fsutil::home_dir()?, request)
}

fn preview_at(home: &Path, request: &McpChangeRequest) -> Result<Vec<McpTargetPreview>, AppError> {
    Ok(steps_by_client(home, request)?
        .into_iter()
        .map(|(client, steps)| {
            let config_path = crate::tools::mcp_store::config_path(home, client)
                .to_string_lossy()
                .to_string();
            match plan_target(home, client, &steps) {
                Ok(planned) => McpTargetPreview {
                    client,
                    config_path,
                    changes: planned.preview_changes(),
                    fingerprint: Some(planned.fingerprint()),
                    notices: planned.notices,
                    error: None,
                },
                Err(error) => McpTargetPreview {
                    client,
                    config_path,
                    changes: Vec::new(),
                    notices: Vec::new(),
                    fingerprint: None,
                    error: Some(error),
                },
            }
        })
        .collect())
}

pub fn execute(
    db: &DbPool,
    request: &McpChangeRequest,
    expected: &[McpExpectedTarget],
) -> Result<Vec<McpTargetResult>, AppError> {
    let _config_lock = crate::fsutil::lock_client_configs();
    execute_at(&crate::fsutil::home_dir()?, db, request, expected)
}

fn execute_at(
    home: &Path,
    db: &DbPool,
    request: &McpChangeRequest,
    expected: &[McpExpectedTarget],
) -> Result<Vec<McpTargetResult>, AppError> {
    let targets = steps_by_client(home, request)?;
    Ok(targets
        .into_iter()
        .map(|(client, steps)| {
            let outcome = expected
                .iter()
                .find(|target| target.client == client)
                .ok_or_else(changed_error)
                .and_then(|target| write_target(home, db, client, &steps, &target.fingerprint));
            McpTargetResult {
                client,
                outcome: outcome.unwrap_or_else(|error| McpTargetOutcome::Failed { error }),
            }
        })
        .collect())
}

/// 旧入口(没有预览):先把全部目标校验完,任何一个不合法就一个都不写;写入阶段有
/// 失败则报错,并说明哪些已经写了。
pub fn execute_without_preview(
    home: &Path,
    db: &DbPool,
    request: &McpChangeRequest,
) -> Result<(), AppError> {
    let _config_lock = crate::fsutil::lock_client_configs();
    let mut expected = Vec::new();
    for target in preview_at(home, request)? {
        match (target.fingerprint, target.error) {
            (Some(fingerprint), None) => expected.push(McpExpectedTarget {
                client: target.client,
                fingerprint,
            }),
            (_, Some(error)) => return Err(error),
            (None, None) => return Err(changed_error()),
        }
    }
    let results = execute_at(home, db, request, &expected)?;
    let names = |is_wanted: fn(&McpTargetOutcome) -> bool| {
        results
            .iter()
            .filter(|result| is_wanted(&result.outcome))
            .map(|result| result.client.display_name())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let first_error = results.iter().find_map(|result| match &result.outcome {
        McpTargetOutcome::Failed { error } => Some(error.clone()),
        _ => None,
    });
    let Some(error) = first_error else {
        return Ok(());
    };
    if results.len() == 1 {
        return Err(error);
    }
    Err(AppError::new(
        codes::MCP_PARTIAL_FAILURE,
        format!(
            "Failed for {}: {}",
            names(|outcome| matches!(outcome, McpTargetOutcome::Failed { .. })),
            error.message
        ),
    )
    .with_detail(format!(
        "Already written: {}",
        names(|outcome| matches!(outcome, McpTargetOutcome::Written { .. }))
    )))
}

fn changed_error() -> AppError {
    AppError::new(
        codes::MCP_CONFIG_CHANGED,
        "The MCP configuration changed after the preview, so nothing was written",
    )
    .with_suggestion("Preview the change again and retry")
}

fn write_target(
    home: &Path,
    db: &DbPool,
    client: ClientId,
    steps: &[Step],
    expected_fingerprint: &str,
) -> Result<McpTargetOutcome, AppError> {
    let mut attempt = 1;
    loop {
        let planned = plan_target(home, client, steps)?;
        if planned.fingerprint() != expected_fingerprint {
            return Err(changed_error());
        }
        if !planned.has_changes() {
            return Ok(McpTargetOutcome::Unchanged);
        }
        match commit(db, &planned) {
            Err(error)
                if error.code == codes::CLIENT_CONFIG_CHANGED && attempt < MAX_WRITE_ATTEMPTS =>
            {
                attempt += 1;
            }
            Err(error) => return Err(error),
            Ok(undo_history_id) => return Ok(McpTargetOutcome::Written { undo_history_id }),
        }
    }
}

fn commit(db: &DbPool, planned: &PlannedTarget) -> Result<String, AppError> {
    let file = planned_file(&planned.file, &planned.before_text)?;
    let snapshot = ClientSnapshot {
        files: vec![SnapshotFile::from_planned(&file)],
    };
    let plan = ChangePlan {
        files: vec![file],
        ..Default::default()
    };
    with_snapshot_backup(
        db,
        &history_client_id(planned.file.client),
        "mcp",
        &snapshot,
        "MCP servers",
        || plan.commit(codes::MCP_CONFIG_WRITE_FAILED),
    )
    .map(|((), history_id)| history_id)
}

fn planned_file(file: &McpConfigFile, before_text: &str) -> Result<PlannedFile, AppError> {
    let name = file
        .path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    // 新建的文件含 env 密钥,只给本人读写;已有文件保留原权限。
    let mode = file.original.is_none().then_some(SECRET_FILE_MODE);
    Ok(PlannedFile {
        backup_section: Some(before_text.to_string()),
        ..PlannedFile::new(
            &name,
            file.path.clone(),
            file.original.clone(),
            Some(file.render()?),
            mode,
        )
    })
}

const HISTORY_PREFIX: &str = "mcp_";

/// MCP 改动的历史与客户端接入的历史分开保留。
pub fn history_client_id(client: ClientId) -> String {
    format!("{HISTORY_PREFIX}{}", client.as_str())
}

pub fn is_mcp_history(history_client_id: &str) -> bool {
    history_client_id.starts_with(HISTORY_PREFIX)
}

/// 恢复一份只含 MCP 部分的快照:文件其余内容保持现状。
pub fn plan_restore(
    history_client_id: &str,
    snapshot_file: &SnapshotFile,
) -> Result<PlannedFile, AppError> {
    let client = crate::tools::mcp_store::parse_client(
        history_client_id
            .strip_prefix(HISTORY_PREFIX)
            .unwrap_or_default(),
    )?;
    let mut file = McpConfigFile::open_at(client, (&snapshot_file.absolute_path).into())?;
    let before_text = file.section_text();
    file.restore_section(&snapshot_file.content)?;
    let mut planned = planned_file(&file, &before_text)?;
    // 当时还没有这个文件,现在去掉 MCP 部分后也不剩别的内容 → 回到没有文件。
    let is_empty = planned
        .after
        .as_deref()
        .is_some_and(|text| matches!(text.trim(), "" | "{}"));
    if !snapshot_file.existed && is_empty {
        planned.after = None;
    }
    Ok(planned)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn database() -> DbPool {
        let pool = r2d2::Pool::builder()
            .max_size(1)
            .build(r2d2_sqlite::SqliteConnectionManager::memory())
            .unwrap();
        crate::storage::migrations::run_migrations(&pool.get().unwrap()).unwrap();
        pool
    }

    fn write(home: &Path, client: ClientId, content: &str) {
        let path = crate::tools::mcp_store::config_path(home, client);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(home: &Path, client: ClientId) -> String {
        std::fs::read_to_string(crate::tools::mcp_store::config_path(home, client)).unwrap()
    }

    fn user(client: ClientId) -> McpLocation {
        McpLocation {
            client,
            scope: McpScope::User,
        }
    }

    fn expected(previews: &[McpTargetPreview]) -> Vec<McpExpectedTarget> {
        previews
            .iter()
            .filter_map(|p| {
                Some(McpExpectedTarget {
                    client: p.client,
                    fingerprint: p.fingerprint.clone()?,
                })
            })
            .collect()
    }

    fn sync_request(targets: &[ClientId]) -> McpChangeRequest {
        McpChangeRequest::Sync {
            source: user(ClientId::ClaudeCode),
            name: "docs".into(),
            targets: targets.iter().copied().map(user).collect(),
        }
    }

    const REMOTE: &str = r#"{"login":"me","mcpServers":{"docs":{"type":"http","url":"https://m.example/mcp?token=abc","headers":{"Authorization":"Bearer sk-live-123456"}}}}"#;

    #[test]
    fn matrix_reports_only_problems_it_can_be_sure_of() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(
            home,
            ClientId::Codex,
            "[mcp_servers.gone]\ncommand = \"/no/such/program\"\nenv = { TOKEN = \"\" }\n[mcp_servers.bare]\ncommand = \"surely-not-in-path\"\n",
        );
        let matrix = matrix_at(home);
        let issues = |name: &str| {
            let row = matrix.servers.iter().find(|row| row.name == name).unwrap();
            row.cells[0].issues.clone()
        };
        assert_eq!(issues("gone"), ["command_not_found", "env_value_missing"]);
        assert!(issues("bare").is_empty());
    }

    #[test]
    fn matrix_compares_content_not_names() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(home, ClientId::ClaudeCode, REMOTE);
        write(
            home,
            ClientId::Codex,
            "[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"--api-key\", \"plain-secret\"]\nenv = { TOKEN = \"tok-secret-value\" }\n",
        );
        write(home, ClientId::OpenCode, "{ broken sk-live-123456");
        let matrix = matrix_at(home);
        let row = &matrix.servers[0];
        assert_eq!(row.name, "docs");
        assert!(!row.is_consistent);
        for field in [
            "transport",
            "url",
            "command",
            "env.TOKEN",
            "headers.Authorization",
        ] {
            assert!(row.differing_fields.iter().any(|f| f == field), "{field}");
        }
        assert_eq!(row.missing_clients, vec![ClientId::Gemini]);
        let broken = matrix
            .clients
            .iter()
            .find(|c| c.client == ClientId::OpenCode)
            .unwrap();
        assert!(broken.read_error.is_some());
        let text = serde_json::to_string(&matrix).unwrap();
        for secret in ["sk-live-123456", "plain-secret", "tok-secret", "token=abc"] {
            assert!(!text.contains(secret), "{secret} leaked");
        }

        write(home, ClientId::OpenCode, "{}");
        let request = sync_request(&[ClientId::Codex, ClientId::Gemini, ClientId::OpenCode]);
        let previews = preview_at(home, &request).unwrap();
        let text = serde_json::to_string(&previews).unwrap();
        assert!(!text.contains("sk-live-123456") && !text.contains("token=abc"));
        let results = execute_at(home, &database(), &request, &expected(&previews)).unwrap();
        assert!(
            results
                .iter()
                .all(|r| matches!(r.outcome, McpTargetOutcome::Written { .. })),
            "{results:?}"
        );
        let row = matrix_at(home).servers.remove(0);
        assert!(row.is_consistent, "{:?}", row.differing_fields);
        assert!(row.missing_clients.is_empty());
    }

    /// 停用的 server 导出再导入后仍是停用,工作目录和请求头也不丢。
    #[test]
    fn export_and_import_keep_disabled_state_and_remote_fields() {
        let _guard = crate::test_utils::FS_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let temp = crate::test_utils::setup_temp_home();
        let text = "[mcp_servers.a]\ncommand = \"npx\"\nargs = []\ncwd = \"/work\"\nenabled = false\n\n[mcp_servers.b]\nurl = \"https://b.example\"\nhttp_headers = { X-Team = \"t\" }\n";
        write(&temp, ClientId::Codex, text);
        let servers = || {
            McpConfigFile::open(&temp, ClientId::Codex)
                .unwrap()
                .servers()
                .unwrap()
        };
        let original = servers();
        let payload = crate::tools::mcp::export_config(true).unwrap();
        write(&temp, ClientId::Codex, "");
        crate::tools::mcp::import_config(&database(), &payload, Vec::new()).unwrap();
        assert_eq!(servers(), original);
        crate::test_utils::cleanup(&temp);
    }

    /// 一个目标失败:其余照常写入,失败的如实报告。
    #[test]
    fn sync_reports_each_client_separately() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(home, ClientId::ClaudeCode, REMOTE);
        write(home, ClientId::Gemini, "{ broken");
        let request = sync_request(&[ClientId::Gemini, ClientId::Codex]);
        let previews = preview_at(home, &request).unwrap();
        assert!(previews[0].error.is_some() && previews[1].error.is_none());
        let results = execute_at(home, &database(), &request, &expected(&previews)).unwrap();
        assert!(matches!(
            results[0].outcome,
            McpTargetOutcome::Failed { .. }
        ));
        assert!(matches!(
            results[1].outcome,
            McpTargetOutcome::Written { .. }
        ));
        assert_eq!(read(home, ClientId::Gemini), "{ broken");
        assert!(read(home, ClientId::Codex).contains("https://m.example/mcp?token=abc"));
    }

    #[test]
    fn write_is_refused_when_mcp_changed_but_not_for_unrelated_edits() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let db = database();
        write(home, ClientId::ClaudeCode, REMOTE);
        let request = McpChangeRequest::Delete {
            location: user(ClientId::ClaudeCode),
            name: "docs".into(),
        };
        let expected = expected(&preview_at(home, &request).unwrap());
        write(
            home,
            ClientId::ClaudeCode,
            &REMOTE.replace("m.example", "n.example"),
        );
        let results = execute_at(home, &db, &request, &expected).unwrap();
        match &results[0].outcome {
            McpTargetOutcome::Failed { error } => assert_eq!(error.code, codes::MCP_CONFIG_CHANGED),
            other => panic!("{other:?}"),
        }
        // Claude Code 自己更新了登录信息:MCP 没变,可以写,且新登录信息保留。
        write(
            home,
            ClientId::ClaudeCode,
            &REMOTE.replace("\"me\"", "\"new\""),
        );
        let results = execute_at(home, &db, &request, &expected).unwrap();
        assert!(matches!(
            results[0].outcome,
            McpTargetOutcome::Written { .. }
        ));
        let text = read(home, ClientId::ClaudeCode);
        assert!(text.contains("\"new\"") && !text.contains("docs"));
    }

    #[test]
    fn mcp_change_can_be_undone_without_touching_the_rest_of_the_file() {
        let _guard = crate::test_utils::FS_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let temp = crate::test_utils::setup_temp_home();
        let db = database();
        write(&temp, ClientId::ClaudeCode, REMOTE);
        let request = sync_request(&[ClientId::Codex]);
        let written = execute(&db, &request, &expected(&preview(&request).unwrap())).unwrap();
        let delete = McpChangeRequest::Delete {
            location: user(ClientId::ClaudeCode),
            name: "docs".into(),
        };
        let deleted = execute(&db, &delete, &expected(&preview(&delete).unwrap())).unwrap();
        write(
            &temp,
            ClientId::ClaudeCode,
            &read(&temp, ClientId::ClaudeCode).replace("\"me\"", "\"later\""),
        );
        let undo = |results: &[McpTargetResult]| match &results[0].outcome {
            McpTargetOutcome::Written { undo_history_id } => {
                crate::tools::client_change::restore_without_preview(&db, undo_history_id).unwrap()
            }
            other => panic!("{other:?}"),
        };
        undo(&deleted);
        let text = read(&temp, ClientId::ClaudeCode);
        assert!(
            text.contains("docs") && text.contains("\"later\""),
            "{text}"
        );
        undo(&written);
        assert!(
            !crate::tools::mcp_store::config_path(&temp, ClientId::Codex).exists(),
            "本来没有的文件撤销后也没有"
        );
        crate::test_utils::cleanup(&temp);
    }

    #[test]
    fn masked_values_round_trip_back_to_the_stored_secret() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(home, ClientId::ClaudeCode, REMOTE);
        write(
            home,
            ClientId::Codex,
            "[mcp_servers.cli]\ncommand = \"npx\"\nargs = [\"-y\", \"--api-key\", \"plain-secret-1\"]\n",
        );
        let matrix = matrix_at(home);
        for (client, name) in [(ClientId::ClaudeCode, "docs"), (ClientId::Codex, "cli")] {
            let row = matrix.servers.iter().find(|r| r.name == name).unwrap();
            let shown = &row.cells[0];
            let values = |items: &[McpMaskedValue]| {
                Some(
                    items
                        .iter()
                        .map(|item| McpEnvInput {
                            key: item.key.clone(),
                            value: item.value.clone(),
                        })
                        .collect(),
                )
            };
            let request = McpChangeRequest::Upsert {
                location: user(client),
                name: name.into(),
                draft: McpServerDraft {
                    command: Some(shown.command.clone()),
                    args: Some(shown.args.clone()),
                    url: shown.url.clone(),
                    headers: values(&shown.headers),
                    env: values(&shown.env),
                    ..Default::default()
                },
            };
            let previews = preview_at(home, &request).unwrap();
            assert!(previews[0].error.is_none(), "{previews:?}");
            assert!(previews[0].changes.is_empty(), "{previews:?}");
        }
        let request = McpChangeRequest::Upsert {
            location: user(ClientId::ClaudeCode),
            name: "docs".into(),
            draft: McpServerDraft {
                url: Some(format!(
                    "https://other.example/?token={}",
                    secret_mask::MASK
                )),
                ..Default::default()
            },
        };
        let error = preview_at(home, &request).unwrap().remove(0).error.unwrap();
        assert_eq!(error.code, codes::MCP_SECRET_PLACEHOLDER);
    }

    #[test]
    fn sync_tells_what_cannot_be_carried_over() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(
            home,
            ClientId::Codex,
            "[mcp_servers.docs]\nurl = \"https://m.example\"\nbearer_token_env_var = \"T\"\nenabled = false\n",
        );
        write(
            home,
            ClientId::ClaudeCode,
            r#"{"mcpServers":{"old":{"type":"sse","url":"https://s.example"}}}"#,
        );
        let request = McpChangeRequest::Sync {
            source: user(ClientId::Codex),
            name: "docs".into(),
            targets: vec![user(ClientId::ClaudeCode)],
        };
        let notices = preview_at(home, &request).unwrap().remove(0).notices;
        let fields: Vec<_> = notices
            .iter()
            .filter_map(|n| match n {
                McpNotice::FieldNotCopied { field, .. } => Some(field.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(fields, vec!["bearer_token_env_var", "enabled"]);

        let request = McpChangeRequest::Sync {
            source: user(ClientId::ClaudeCode),
            name: "old".into(),
            targets: vec![user(ClientId::Codex)],
        };
        let error = preview_at(home, &request).unwrap().remove(0).error.unwrap();
        assert_eq!(error.code, codes::MCP_UNSUPPORTED_TRANSPORT);
    }

    #[test]
    fn import_without_secrets_says_which_are_missing() {
        let home = tempfile::tempdir().unwrap();
        let payload = r#"{"version":1,"servers":[{"name":"a","command":"/bin/echo","env":[{"key":"TOKEN","has_value":true,"is_sensitive":true}],"clients":["gemini"]}]}"#;
        let request = McpChangeRequest::Import {
            payload: payload.into(),
            targets: vec![],
        };
        let preview = preview_at(home.path(), &request).unwrap().remove(0);
        assert_eq!(
            preview.notices,
            vec![McpNotice::SecretMissing {
                server: "a".into(),
                key: "TOKEN".into()
            }]
        );
        assert!(preview.changes.iter().all(|c| !c.key.contains("TOKEN")));
    }
}
