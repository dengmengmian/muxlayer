//! 声明式 Agent Manifest（schema = 1）与内置 Catalog 数据的解析 / 校验。
//!
//! Manifest 是**声明式数据**，不是脚本语言：
//! - 只支持固定 argv 数组 + 受控变量替换，不经过 shell；
//! - 不支持 eval / 任意命令 / 安装脚本 / 表达式 / 动态库；
//! - 解析失败只影响该条目，不阻止 Gateway 启动。
use super::protocol::{ErrorCode, PermissionMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

pub const MANIFEST_SCHEMA: u32 = 1;
pub const MAX_ARGS: usize = 256;
pub const MAX_ARG_BYTES: usize = 8192;
pub const MAX_ARGS_BYTES: usize = 64 * 1024;
pub const MAX_PROMPT_BYTES: usize = 1024 * 1024;
pub const DEFAULT_TIMEOUT_SECS: u64 = 1800;
pub const MAX_TIMEOUT_SECS: u64 = 24 * 60 * 60;
pub const DEFAULT_PROBE_TIMEOUT_SECS: u64 = 5;
pub const MAX_PROBE_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    pub field: String,
    pub message: String,
}

impl ManifestError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
    pub fn code(&self) -> ErrorCode {
        ErrorCode::ManifestInvalid
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}
impl std::error::Error for ManifestError {}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct DiscoverySection {
    #[serde(default)]
    pub bin_names: Vec<String>,
    #[serde(default)]
    pub env_override: Option<String>,
    #[serde(default)]
    pub version_args: Vec<String>,
    #[serde(default)]
    pub version_pattern: Option<String>,
    #[serde(default)]
    pub probe_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct AcpSection {
    #[serde(default)]
    pub protocol_version: Option<u32>,
    #[serde(default)]
    pub env: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunSection {
    pub args: Vec<String>,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Selection-variable conditional args: appended only when the named
    /// variable (`model`, `provider`, `reasoning_effort`) is non-empty.
    #[serde(default)]
    pub args_when: BTreeMap<String, Vec<String>>,
    /// 权限模式条件参数：`read_only` / `workspace_write` 各自追加的 argv。
    #[serde(default)]
    pub args_by_permission: BTreeMap<String, Vec<String>>,
    /// Graceful cancel signal for `interrupt`: only `sigint` is supported.
    #[serde(default)]
    pub cancel_signal: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct OutputSection {
    pub format: String,
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub done_event: Option<String>,
    #[serde(default)]
    pub error_event: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub usage: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    /// Extract `message` only from lines whose event name matches this value.
    #[serde(default)]
    pub message_event: Option<String>,
    /// When set, only lines whose event name is in this list emit progress
    /// events; other lines are still parsed for session/model/error fields.
    #[serde(default)]
    pub progress_events: Option<Vec<String>>,
}

/// 声明式 CLI 审批桥（R1 通用能力）：Agent 在 JSONL stdout 发出审批请求事件，
/// Runner 通过 stdin 写回结构化决定。只支持 JSONL 输出 + 文件 Prompt 输入。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct ApprovalsSection {
    /// stdout 事件名（匹配 output.event 提取到的名称）。
    pub request_event: String,
    /// 写回 stdin 的 JSON 行 `type` 字段（默认 `approval_response`）。
    #[serde(default)]
    pub response_event: Option<String>,
}

/// 通用声明式 CLI 控制通道（R1 通用能力）：Agent 从 stdin 读取 JSON Lines
/// 控制输入（运行中追加消息 steer、取消 cancel），复用 JSONL 审批通道的
/// 同一条 stdin。仅在 Prompt 走 {{prompt_file}}（stdin 空闲）时可用。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct ControlSection {
    /// 目前支持 `stdin_jsonl`。
    pub channel: String,
    /// stdin 控制行的 `type` 值（默认 `steer`）。
    #[serde(default)]
    pub steer_event: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct EnvSection {
    pub allow: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct LimitsSection {
    #[serde(default)]
    pub max_prompt_bytes: Option<usize>,
    #[serde(default)]
    pub max_output_bytes: Option<usize>,
    #[serde(default)]
    pub max_events: Option<usize>,
}

impl LimitsSection {
    pub fn prompt_bytes(&self) -> usize {
        self.max_prompt_bytes
            .unwrap_or(MAX_PROMPT_BYTES)
            .clamp(1024, 16 * 1024 * 1024)
    }
    pub fn output_bytes(&self) -> usize {
        self.max_output_bytes
            .unwrap_or(8 * 1024 * 1024)
            .clamp(4096, 64 * 1024 * 1024)
    }
    pub fn events(&self) -> usize {
        self.max_events.unwrap_or(10_000).clamp(100, 100_000)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct HintCapabilities {
    #[serde(default)]
    pub steer: bool,
    #[serde(default)]
    pub model_selection: bool,
    #[serde(default)]
    pub provider_selection: bool,
    #[serde(default)]
    pub reasoning_effort: bool,
    #[serde(default)]
    pub stream_events: bool,
    #[serde(default)]
    pub structured_output: bool,
    #[serde(default)]
    pub permission_request: bool,
    #[serde(default)]
    pub workspace_write: bool,
    /// 只读权限的执行边界声明：agent_native（Agent 本身只读）或 protocol_permission
    /// （协议层拒绝所有扩权请求）。未声明时该 Manifest 不暴露强 read_only 能力。
    #[serde(default)]
    pub permission_enforcement: Option<String>,
}

/// 用户 / 项目 / 远程目录提供的 Manifest（TOML，schema = 1）。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentManifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub protocol: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub website: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub required_version: Option<String>,
    #[serde(default)]
    pub discovery: Option<DiscoverySection>,
    #[serde(default)]
    pub acp: Option<AcpSection>,
    #[serde(default)]
    pub run: Option<RunSection>,
    #[serde(default)]
    pub resume: Option<RunSection>,
    #[serde(default)]
    pub output: Option<OutputSection>,
    #[serde(default)]
    pub exit_codes: BTreeMap<String, String>,
    /// Map a native structured error-event code to the same vocabulary as
    /// `exit_codes` (e.g. `rate_limit = "rate_limited"`).
    #[serde(default)]
    pub error_codes: BTreeMap<String, String>,
    #[serde(default)]
    pub env: Option<EnvSection>,
    #[serde(default)]
    pub limits: LimitsSection,
    #[serde(default)]
    pub capabilities: Option<HintCapabilities>,
    #[serde(default)]
    pub approvals: Option<ApprovalsSection>,
    #[serde(default)]
    pub control: Option<ControlSection>,
}

impl AgentManifest {
    pub fn is_cli(&self) -> bool {
        self.protocol == "cli"
    }
    pub fn supports_resume(&self) -> bool {
        self.is_cli()
            && self.resume.is_some()
            && self
                .output
                .as_ref()
                .is_some_and(|o| o.format == "jsonl" && o.session_id.is_some())
    }
    pub fn discovery_rules(&self) -> DiscoveryRules {
        let mut rules = DiscoveryRules::from_section(self.discovery.as_ref());
        if rules.bin_names.is_empty() {
            if let Some(name) = command_name(&self.command) {
                rules.bin_names.push(name);
            }
        }
        rules
    }
    /// 仅返回 manifest 显式配置的 [run]/[resume] timeout，未配置则 None。
    pub fn configured_timeout_secs(&self) -> Option<u64> {
        self.run
            .as_ref()
            .and_then(|r| r.timeout_secs)
            .or_else(|| self.resume.as_ref().and_then(|r| r.timeout_secs))
    }
    pub fn timeout_secs(&self) -> u64 {
        self.run
            .as_ref()
            .and_then(|r| r.timeout_secs)
            .or_else(|| self.resume.as_ref().and_then(|r| r.timeout_secs))
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
    }
}

/// Catalog 条目的发现规则（转换后与 Manifest 同一结构）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DiscoveryRules {
    pub bin_names: Vec<String>,
    pub env_override: Option<String>,
    pub version_args: Vec<String>,
    pub version_pattern: Option<String>,
    pub probe_timeout_secs: u64,
}

impl DiscoveryRules {
    pub fn from_section(section: Option<&DiscoverySection>) -> Self {
        match section {
            Some(s) => Self {
                bin_names: s.bin_names.clone(),
                env_override: s.env_override.clone(),
                version_args: s.version_args.clone(),
                version_pattern: s.version_pattern.clone(),
                probe_timeout_secs: s
                    .probe_timeout_secs
                    .unwrap_or(DEFAULT_PROBE_TIMEOUT_SECS)
                    .clamp(1, MAX_PROBE_TIMEOUT_SECS),
            },
            None => Self {
                probe_timeout_secs: DEFAULT_PROBE_TIMEOUT_SECS,
                ..Self::default()
            },
        }
    }
}

/// 内置 Catalog 文件（随包只读数据，编译进 binary）。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogFile {
    pub schema: u32,
    pub agent: Vec<CatalogEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// native | acp
    pub protocol: String,
    /// native 条的内部 Adapter 标识：native-claude / native-codex / native-pi-rpc / unsupported
    #[serde(default)]
    pub adapter: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub website: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub install_hint: String,
    #[serde(default)]
    pub discovery: Option<DiscoverySection>,
    #[serde(default)]
    pub capabilities: Option<HintCapabilities>,
    /// 该条目的说明（例如为何暂不支持）。
    #[serde(default)]
    pub note: String,
}

pub fn parse_manifest(raw: &str) -> Result<AgentManifest, ManifestError> {
    let manifest: AgentManifest = toml::from_str(raw).map_err(|e| {
        let message = e.to_string();
        ManifestError::new("manifest", first_line(&message))
    })?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

pub fn parse_catalog(raw: &str) -> Result<CatalogFile, ManifestError> {
    let catalog: CatalogFile = toml::from_str(raw)
        .map_err(|e| ManifestError::new("catalog", first_line(&e.to_string())))?;
    if catalog.schema != MANIFEST_SCHEMA {
        return Err(ManifestError::new(
            "schema",
            format!(
                "unsupported catalog schema {} (expected {MANIFEST_SCHEMA})",
                catalog.schema
            ),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for entry in &catalog.agent {
        validate_id(&entry.id, "id")?;
        if !seen.insert(entry.id.clone()) {
            return Err(ManifestError::new(
                "id",
                format!("duplicate catalog id `{}`", entry.id),
            ));
        }
        validate_display_name(&entry.name)?;
        validate_platforms(&[])?;
        if entry.protocol != "native" && entry.protocol != "acp" {
            return Err(ManifestError::new(
                "protocol",
                format!(
                    "catalog entry `{}` has unsupported protocol `{}`",
                    entry.id, entry.protocol
                ),
            ));
        }
        validate_command(&entry.command, "command")?;
        validate_args(&entry.args, &["cwd"], "args")?;
        validate_aliases(&entry.aliases, &entry.id)?;
        if let Some(discovery) = &entry.discovery {
            validate_discovery(discovery, &entry.command, false)?;
        }
        if let Some(caps) = &entry.capabilities {
            validate_hints(caps)?;
        }
    }
    Ok(catalog)
}

fn first_line(message: &str) -> String {
    message
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(message)
        .trim()
        .to_string()
}

pub fn validate_id(id: &str, field: &str) -> Result<(), ManifestError> {
    let valid = (1..=64).contains(&id.len())
        && id
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if !valid {
        return Err(ManifestError::new(
            field,
            "id must match ^[a-z0-9][a-z0-9._-]{0,63}$",
        ));
    }
    Ok(())
}

fn validate_display_name(name: &str) -> Result<(), ManifestError> {
    if name.trim().is_empty() || name.chars().count() > 128 {
        return Err(ManifestError::new(
            "name",
            "name must be 1..=128 characters",
        ));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(ManifestError::new(
            "name",
            "name must not contain control characters",
        ));
    }
    Ok(())
}

fn validate_aliases(aliases: &[String], id: &str) -> Result<(), ManifestError> {
    if aliases.len() > 8 {
        return Err(ManifestError::new(
            "aliases",
            "at most 8 aliases are allowed",
        ));
    }
    for alias in aliases {
        validate_id(alias, "aliases")?;
        if alias == id {
            return Err(ManifestError::new(
                "aliases",
                "alias must not equal the agent id",
            ));
        }
    }
    Ok(())
}

fn validate_platforms(platforms: &[String]) -> Result<(), ManifestError> {
    for platform in platforms {
        if !matches!(platform.as_str(), "macos" | "linux" | "windows") {
            return Err(ManifestError::new(
                "platforms",
                format!("unknown platform `{platform}` (expected macos, linux or windows)"),
            ));
        }
    }
    Ok(())
}

pub fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// command 必须是绝对路径或单个命令名；不允许 shell 字符串 / 管道 / 重定向。
pub fn validate_command(command: &str, field: &str) -> Result<(), ManifestError> {
    if command.is_empty() || command.len() > 1024 {
        return Err(ManifestError::new(field, "command must be 1..=1024 bytes"));
    }
    if command.chars().any(|c| c.is_control()) {
        return Err(ManifestError::new(
            field,
            "command must not contain control characters",
        ));
    }
    if command.contains('/') || command.contains('\\') {
        let path = std::path::Path::new(command);
        if cfg!(unix) && !path.is_absolute() {
            return Err(ManifestError::new(
                field,
                "command with a path separator must be an absolute path",
            ));
        }
        if path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(ManifestError::new(
                field,
                "command must not contain `..` components",
            ));
        }
        if command.ends_with('/') || command.ends_with('\\') {
            return Err(ManifestError::new(
                field,
                "command must not end with a path separator",
            ));
        }
        return Ok(());
    }
    if !is_single_component(command) {
        return Err(ManifestError::new(
            field,
            "command name must match ^[A-Za-z0-9._+-]+$",
        ));
    }
    Ok(())
}

fn is_single_component(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

pub fn command_name(command: &str) -> Option<String> {
    if command.contains('/') || command.contains('\\') {
        return None;
    }
    is_single_component(command).then(|| command.to_string())
}

fn validate_args(args: &[String], allowed_vars: &[&str], field: &str) -> Result<(), ManifestError> {
    if args.len() > MAX_ARGS {
        return Err(ManifestError::new(
            field,
            format!("at most {MAX_ARGS} args are allowed"),
        ));
    }
    let mut total = 0usize;
    for arg in args {
        total += arg.len();
        if arg.len() > MAX_ARG_BYTES {
            return Err(ManifestError::new(
                field,
                format!("arg exceeds {MAX_ARG_BYTES} bytes"),
            ));
        }
        if arg.chars().any(|c| c == '\0') {
            return Err(ManifestError::new(field, "arg must not contain NUL"));
        }
        validate_template(arg, allowed_vars)
            .map_err(|message| ManifestError::new(field, message))?;
    }
    if total > MAX_ARGS_BYTES {
        return Err(ManifestError::new(
            field,
            format!("total args exceed {MAX_ARGS_BYTES} bytes"),
        ));
    }
    Ok(())
}

fn validate_env_names(names: &[String], field: &str) -> Result<(), ManifestError> {
    if names.len() > 64 {
        return Err(ManifestError::new(
            field,
            "at most 64 environment variables are allowed",
        ));
    }
    for name in names {
        if !is_env_name(name) {
            return Err(ManifestError::new(
                field,
                format!("invalid environment variable name `{name}`"),
            ));
        }
    }
    Ok(())
}

pub fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_uppercase() || first == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn validate_discovery(
    section: &DiscoverySection,
    command: &str,
    require_bin_names: bool,
) -> Result<(), ManifestError> {
    if section.bin_names.len() > 16 {
        return Err(ManifestError::new(
            "discovery.bin_names",
            "at most 16 names",
        ));
    }
    for name in &section.bin_names {
        if !is_single_component(name) {
            return Err(ManifestError::new(
                "discovery.bin_names",
                format!("bin name `{name}` must be a single file name (no path separators)"),
            ));
        }
    }
    if require_bin_names && section.bin_names.is_empty() && command_name(command).is_none() {
        return Err(ManifestError::new(
            "discovery.bin_names",
            "bin_names must be non-empty when command is an absolute path",
        ));
    }
    if let Some(key) = &section.env_override {
        if !is_env_name(key) {
            return Err(ManifestError::new(
                "discovery.env_override",
                "env_override must match ^[A-Z_][A-Z0-9_]*$",
            ));
        }
    }
    if section.version_args.len() > 16 {
        return Err(ManifestError::new(
            "discovery.version_args",
            "at most 16 args",
        ));
    }
    for arg in &section.version_args {
        if arg.len() > 1024 || arg.contains('\0') {
            return Err(ManifestError::new(
                "discovery.version_args",
                "invalid version arg",
            ));
        }
        if arg.contains("{{") || arg.contains("}}") {
            return Err(ManifestError::new(
                "discovery.version_args",
                "templates are not allowed in version probes",
            ));
        }
    }
    if let Some(pattern) = &section.version_pattern {
        if pattern.len() > 256 {
            return Err(ManifestError::new(
                "discovery.version_pattern",
                "version_pattern must be at most 256 bytes",
            ));
        }
        regex::Regex::new(pattern).map_err(|e| {
            ManifestError::new("discovery.version_pattern", format!("invalid regex: {e}"))
        })?;
    }
    if let Some(timeout) = section.probe_timeout_secs {
        if !(1..=MAX_PROBE_TIMEOUT_SECS).contains(&timeout) {
            return Err(ManifestError::new(
                "discovery.probe_timeout_secs",
                format!("probe_timeout_secs must be 1..={MAX_PROBE_TIMEOUT_SECS}"),
            ));
        }
    }
    Ok(())
}

fn validate_hints(caps: &HintCapabilities) -> Result<(), ManifestError> {
    // R1：workspace_write 仅在 agent_native 执行边界下可用（写权限声明需真实强制手段）。
    if caps.workspace_write && caps.permission_enforcement.as_deref() != Some("agent_native") {
        return Err(ManifestError::new(
            "capabilities.workspace_write",
            "workspace_write hint requires permission_enforcement = \"agent_native\"",
        ));
    }
    if let Some(enforcement) = &caps.permission_enforcement {
        if !matches!(enforcement.as_str(), "agent_native" | "protocol_permission") {
            return Err(ManifestError::new(
                "capabilities.permission_enforcement",
                "permission_enforcement must be agent_native or protocol_permission",
            ));
        }
    }
    Ok(())
}

fn validate_pointer(pointer: &str, field: &str) -> Result<(), ManifestError> {
    parse_pointer(pointer)
        .map(|_| ())
        .map_err(|message| ManifestError::new(field, message))
}

fn validate_required_version(value: &str) -> Result<(), ManifestError> {
    let trimmed = value.trim();
    let digits = trimmed
        .strip_prefix(">=")
        .or_else(|| trimmed.strip_prefix('='))
        .unwrap_or(trimmed)
        .trim();
    let mut parts = digits.split('.');
    let ok = (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    }) && parts.next().is_none();
    if !ok {
        return Err(ManifestError::new(
            "required_version",
            "required_version must be a semver like `1.2.3` or `>=1.2.3`",
        ));
    }
    Ok(())
}

pub fn validate_manifest(m: &AgentManifest) -> Result<(), ManifestError> {
    if m.schema != MANIFEST_SCHEMA {
        return Err(ManifestError::new(
            "schema",
            format!(
                "unsupported schema version {} (expected {MANIFEST_SCHEMA}); upgrade MuxLayer or fix the manifest",
                m.schema
            ),
        ));
    }
    validate_id(&m.id, "id")?;
    validate_display_name(&m.name)?;
    validate_aliases(&m.aliases, &m.id)?;
    validate_platforms(&m.platforms)?;
    validate_command(&m.command, "command")?;
    if m.description.chars().count() > 2000 {
        return Err(ManifestError::new("description", "description is too long"));
    }
    if let Some(version) = &m.required_version {
        validate_required_version(version)?;
    }
    match m.protocol.as_str() {
        "acp" => {
            if m.run.is_some() || m.resume.is_some() || m.output.is_some() {
                return Err(ManifestError::new(
                    "protocol",
                    "protocol = \"acp\" must not declare [run], [resume] or [output]",
                ));
            }
            if !m.exit_codes.is_empty()
                || !m.error_codes.is_empty()
                || m.env.is_some()
                || m.limits.max_prompt_bytes.is_some()
            {
                return Err(ManifestError::new(
                    "protocol",
                    "protocol = \"acp\" must not declare CLI-only sections",
                ));
            }
            validate_args(&m.args, &["cwd"], "args")?;
            if let Some(acp) = &m.acp {
                if let Some(version) = acp.protocol_version {
                    if version != 1 {
                        return Err(ManifestError::new(
                            "acp.protocol_version",
                            format!("unsupported ACP protocol_version {version} (supported: 1)"),
                        ));
                    }
                }
                if let Some(env) = &acp.env {
                    validate_env_names(env, "acp.env")?;
                }
            }
        }
        "cli" => {
            if m.acp.is_some() {
                return Err(ManifestError::new(
                    "acp",
                    "[acp] is only valid with protocol = \"acp\"",
                ));
            }
            let run = m.run.as_ref().ok_or_else(|| {
                ManifestError::new("run", "protocol = \"cli\" requires a [run] section")
            })?;
            let output = m.output.as_ref().ok_or_else(|| {
                ManifestError::new("output", "protocol = \"cli\" requires an [output] section")
            })?;
            validate_run_section(run, "run", true)?;
            if let Some(resume) = &m.resume {
                validate_run_section(resume, "resume", false)?;
            }
            validate_output_section(output)?;
            validate_args(&m.args, &["cwd"], "args")?;
            for (key, value) in &m.exit_codes {
                if key.parse::<i32>().is_err() {
                    return Err(ManifestError::new(
                        "exit_codes",
                        format!("exit code `{key}` must be an integer"),
                    ));
                }
                if value.trim().is_empty() || value.len() > 64 {
                    return Err(ManifestError::new(
                        "exit_codes",
                        format!("exit code mapping for `{key}` is invalid"),
                    ));
                }
            }
            for (key, value) in &m.error_codes {
                if key.trim().is_empty() || key.len() > 128 || key.contains('$') {
                    return Err(ManifestError::new(
                        "error_codes",
                        format!("native error code `{key}` is invalid"),
                    ));
                }
                if value.trim().is_empty() || value.len() > 64 || value.contains('$') {
                    return Err(ManifestError::new(
                        "error_codes",
                        format!("error code mapping for `{key}` is invalid"),
                    ));
                }
            }
            if let Some(env) = &m.env {
                validate_env_names(&env.allow, "env.allow")?;
            }
            if let Some(limits) = Some(&m.limits) {
                if let Some(bytes) = limits.max_prompt_bytes {
                    if !(1024..=16 * 1024 * 1024).contains(&bytes) {
                        return Err(ManifestError::new(
                            "limits.max_prompt_bytes",
                            "max_prompt_bytes must be 1024..=16777216",
                        ));
                    }
                }
                if let Some(bytes) = limits.max_output_bytes {
                    if !(4096..=64 * 1024 * 1024).contains(&bytes) {
                        return Err(ManifestError::new(
                            "limits.max_output_bytes",
                            "max_output_bytes must be 4096..=67108864",
                        ));
                    }
                }
                if let Some(events) = limits.max_events {
                    if !(100..=100_000).contains(&events) {
                        return Err(ManifestError::new(
                            "limits.max_events",
                            "max_events must be 100..=100000",
                        ));
                    }
                }
            }
        }
        "external" => {
            return Err(ManifestError::new(
                "protocol",
                "protocol = \"external\" is not supported; implement the external adapter as an ACP v1 server and use protocol = \"acp\"",
            ));
        }
        other => {
            return Err(ManifestError::new(
                "protocol",
                format!("unsupported protocol `{other}` (expected acp or cli)"),
            ));
        }
    }
    if let Some(approvals) = &m.approvals {
        if m.protocol != "cli" {
            return Err(ManifestError::new(
                "approvals",
                "[approvals] is only valid with protocol = \"cli\"",
            ));
        }
        let bad_name = |value: &str| {
            value.is_empty() || value.len() > 128 || value.contains('$') || value.contains('\n')
        };
        if bad_name(&approvals.request_event) {
            return Err(ManifestError::new(
                "approvals.request_event",
                "request_event must be a plain event name",
            ));
        }
        if approvals.response_event.as_deref().is_some_and(bad_name) {
            return Err(ManifestError::new(
                "approvals.response_event",
                "response_event must be a plain event name",
            ));
        }
        let output_jsonl = m
            .output
            .as_ref()
            .is_some_and(|o| o.format == "jsonl" && o.event.is_some());
        if !output_jsonl {
            return Err(ManifestError::new(
                "approvals",
                "[approvals] requires output.format = \"jsonl\" with output.event",
            ));
        }
        let run_uses_file = m
            .run
            .as_ref()
            .is_some_and(|run| run.args.iter().any(|a| a.contains("{{prompt_file}}")));
        if !run_uses_file {
            return Err(ManifestError::new(
                "approvals",
                "[approvals] requires prompt input via {{prompt_file}} so stdin remains available for approval responses",
            ));
        }
        if let Some(resume) = &m.resume {
            if !resume
                .args
                .iter()
                .any(|arg| arg.contains("{{prompt_file}}"))
            {
                return Err(ManifestError::new(
                    "approvals",
                    "[approvals] requires resume prompt input via {{prompt_file}} so stdin remains available for approval responses",
                ));
            }
        }
    }
    if let Some(control) = &m.control {
        if control.channel != "stdin_jsonl" {
            return Err(ManifestError::new(
                "control.channel",
                "control.channel must be \"stdin_jsonl\"",
            ));
        }
        for (name, field) in [(control.steer_event.as_deref(), "control.steer_event")] {
            if let Some(name) = name {
                if name.is_empty()
                    || name.len() > 64
                    || !name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                {
                    return Err(ManifestError::new(
                        field,
                        "control event name must be a plain event name",
                    ));
                }
            }
        }
        let run_uses_file = m
            .run
            .as_ref()
            .is_some_and(|run| run.args.iter().any(|a| a.contains("{{prompt_file}}")));
        if !run_uses_file {
            return Err(ManifestError::new(
                "control.channel",
                "[control] requires prompt input via {{prompt_file}} so stdin remains available for control lines",
            ));
        }
        if let Some(resume) = &m.resume {
            if !resume
                .args
                .iter()
                .any(|arg| arg.contains("{{prompt_file}}"))
            {
                return Err(ManifestError::new(
                    "control.channel",
                    "[control] requires resume prompt input via {{prompt_file}} so stdin remains available for control lines",
                ));
            }
        }
        let output_jsonl = m
            .output
            .as_ref()
            .is_some_and(|o| o.format == "jsonl" && o.event.is_some());
        if !output_jsonl {
            return Err(ManifestError::new(
                "control.channel",
                "[control] requires output.format = \"jsonl\" with output.event",
            ));
        }
    }
    if let Some(discovery) = &m.discovery {
        validate_discovery(discovery, &m.command, true)?;
    }
    if let Some(caps) = &m.capabilities {
        validate_hints(caps)?;
        if caps.steer && m.protocol == "cli" && m.control.is_none() {
            return Err(ManifestError::new(
                "capabilities.steer",
                "CLI manifests must declare [control] to advertise steer",
            ));
        }
        if m.protocol == "cli"
            && caps.permission_enforcement.as_deref() == Some("protocol_permission")
        {
            return Err(ManifestError::new(
                "capabilities.permission_enforcement",
                "protocol_permission is only supported for protocol = \"acp\"; CLI manifests must use agent_native",
            ));
        }
    }
    if m.website.len() > 512 || m.license.len() > 128 || m.icon.len() > 256 || m.vendor.len() > 128
    {
        return Err(ManifestError::new(
            "metadata",
            "website/license/icon/vendor field is too long",
        ));
    }
    Ok(())
}

fn validate_run_section(
    section: &RunSection,
    field: &str,
    is_run: bool,
) -> Result<(), ManifestError> {
    let mut allowed = vec![
        "cwd",
        "session_dir",
        "model",
        "provider",
        "agent_id",
        "reasoning_effort",
        "add_dir",
    ];
    let input = section.input.as_deref().unwrap_or("stdin");
    if input != "stdin" && input != "arg" {
        return Err(ManifestError::new(
            format!("{field}.input"),
            "input must be \"stdin\" or \"arg\"",
        ));
    }
    allowed.push("prompt_file");
    if input == "arg" {
        allowed.push("prompt");
    }
    if !is_run {
        allowed.push("session_id");
    }
    validate_args(&section.args, &allowed, &format!("{field}.args"))?;
    if !is_run {
        let uses_session_id = section.args.iter().any(|arg| {
            parse_template(arg, &allowed).is_ok_and(|parts| {
                parts
                    .iter()
                    .any(|part| matches!(part, TemplatePart::Var(name) if name == "session_id"))
            })
        });
        if !uses_session_id {
            return Err(ManifestError::new(
                format!("{field}.args"),
                "resume.args must reference {{session_id}} so the native session is actually resumed",
            ));
        }
    }
    if input == "arg" {
        let uses_prompt = section.args.iter().any(|arg| arg.contains("{{prompt}}"));
        let uses_prompt_file = section
            .args
            .iter()
            .any(|arg| arg.contains("{{prompt_file}}"));
        if uses_prompt && uses_prompt_file {
            return Err(ManifestError::new(
                format!("{field}.args"),
                "{{prompt}} and {{prompt_file}} cannot both be used in the same arg list",
            ));
        }
        if uses_prompt_file {
            // 受保护的 Prompt 文件输入：内容不进入 argv。
        } else {
            let prompt_positions: Vec<usize> = section
                .args
                .iter()
                .enumerate()
                .filter(|(_, arg)| arg.contains("{{prompt}}"))
                .map(|(i, _)| i)
                .collect();
            if prompt_positions.len() != 1 || prompt_positions[0] != section.args.len() - 1 {
                return Err(ManifestError::new(
                    format!("{field}.args"),
                    "with input = \"arg\", {{prompt}} must appear exactly once as the last arg (the runner inserts `--` before it)",
                ));
            }
        }
        if !is_run && section.args.iter().any(|a| a.contains("{{session_id}}")) {
            // resume 需要 session_id，允许在 args 任意位置（包括 prompt 之前）
        }
    }
    if let Some(timeout) = section.timeout_secs {
        if !(1..=MAX_TIMEOUT_SECS).contains(&timeout) {
            return Err(ManifestError::new(
                format!("{field}.timeout_secs"),
                format!("timeout_secs must be 1..={MAX_TIMEOUT_SECS}"),
            ));
        }
    }
    let conditional_allowed = ["model", "provider", "reasoning_effort"];
    for (name, args) in &section.args_when {
        if !conditional_allowed.contains(&name.as_str()) {
            return Err(ManifestError::new(
                format!("{field}.args_when"),
                format!(
                    "args_when key `{name}` is not supported (allowed: {conditional_allowed:?})"
                ),
            ));
        }
        validate_args(
            args,
            &conditional_allowed,
            &format!("{field}.args_when.{name}"),
        )?;
    }
    for (permission, args) in &section.args_by_permission {
        if !matches!(permission.as_str(), "read_only" | "workspace_write") {
            return Err(ManifestError::new(
                format!("{field}.args_by_permission"),
                format!("permission key `{permission}` is not supported (allowed: read_only, workspace_write)"),
            ));
        }
        validate_args(
            args,
            &allowed,
            &format!("{field}.args_by_permission.{permission}"),
        )?;
    }
    if let Some(signal) = &section.cancel_signal {
        if signal != "sigint" {
            return Err(ManifestError::new(
                format!("{field}.cancel_signal"),
                "cancel_signal must be \"sigint\"",
            ));
        }
    }
    Ok(())
}

fn validate_output_section(output: &OutputSection) -> Result<(), ManifestError> {
    match output.format.as_str() {
        "jsonl" => {
            for (value, field) in [
                (&output.event, "output.event"),
                (&output.session_id, "output.session_id"),
                (&output.message, "output.message"),
                (&output.error_message, "output.error_message"),
                (&output.error_code, "output.error_code"),
                (&output.usage, "output.usage"),
                (&output.model, "output.model"),
                (&output.provider, "output.provider"),
            ] {
                if let Some(pointer) = value {
                    validate_pointer(pointer, field)?;
                }
            }
            for (name, field) in [
                (&output.done_event, "output.done_event"),
                (&output.error_event, "output.error_event"),
                (&output.message_event, "output.message_event"),
            ] {
                if let Some(value) = name {
                    if value.is_empty() || value.len() > 128 || value.contains('$') {
                        return Err(ManifestError::new(
                            field,
                            "event name must be a plain string",
                        ));
                    }
                }
            }
            if let Some(events) = &output.progress_events {
                if events.len() > 64 {
                    return Err(ManifestError::new(
                        "output.progress_events",
                        "at most 64 progress events are allowed",
                    ));
                }
                for value in events {
                    if value.is_empty() || value.len() > 128 || value.contains('$') {
                        return Err(ManifestError::new(
                            "output.progress_events",
                            "event name must be a plain string",
                        ));
                    }
                }
            }
        }
        "text" => {
            let has_jsonl_fields = output.event.is_some()
                || output.session_id.is_some()
                || output.message.is_some()
                || output.done_event.is_some()
                || output.error_event.is_some()
                || output.error_message.is_some()
                || output.error_code.is_some()
                || output.usage.is_some()
                || output.model.is_some()
                || output.provider.is_some()
                || output.message_event.is_some()
                || output.progress_events.is_some();
            if has_jsonl_fields {
                return Err(ManifestError::new(
                    "output",
                    "format = \"text\" does not support JSON pointer fields",
                ));
            }
        }
        other => {
            return Err(ManifestError::new(
                "output.format",
                format!("unsupported output format `{other}` (expected jsonl or text)"),
            ));
        }
    }
    Ok(())
}

// ------------------------------------------------------------- templates

pub const TEMPLATE_VARS: [&str; 10] = [
    "cwd",
    "session_id",
    "session_dir",
    "model",
    "provider",
    "agent_id",
    "prompt",
    "prompt_file",
    "reasoning_effort",
    "add_dir",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplatePart {
    Literal(String),
    Var(String),
}

/// 解析受控模板；未知变量、嵌套、未闭合都拒绝。
pub fn validate_template(text: &str, allowed_vars: &[&str]) -> Result<(), String> {
    parse_template(text, allowed_vars).map(|_| ())
}

pub fn parse_template(text: &str, allowed_vars: &[&str]) -> Result<Vec<TemplatePart>, String> {
    let mut parts = Vec::new();
    let mut rest = text;
    let mut literal = String::new();
    loop {
        let Some(open) = rest.find("{{") else {
            if rest.contains("}}") {
                return Err("unexpected `}}` outside a template variable".into());
            }
            literal.push_str(rest);
            break;
        };
        if rest[..open].contains("}}") {
            return Err("unexpected `}}` outside a template variable".into());
        }
        literal.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            return Err("unclosed template variable (missing `}}`)".into());
        };
        let name = after[..close].trim();
        if name.contains("{{") || !TEMPLATE_VARS.contains(&name) {
            return Err(format!(
                "unknown template variable `{{{{{name}}}}}` (allowed: {TEMPLATE_VARS:?})"
            ));
        }
        if !allowed_vars.contains(&name) {
            return Err(format!(
                "template variable `{{{{{name}}}}}` is not allowed in this position"
            ));
        }
        if !literal.is_empty() {
            parts.push(TemplatePart::Literal(std::mem::take(&mut literal)));
        }
        parts.push(TemplatePart::Var(name.to_string()));
        rest = &after[close + 2..];
    }
    if !literal.is_empty() {
        parts.push(TemplatePart::Literal(literal));
    }
    Ok(parts)
}

#[derive(Debug, Clone, Default)]
pub struct TemplateValues {
    pub cwd: String,
    pub session_id: String,
    pub session_dir: String,
    pub model: String,
    pub provider: String,
    pub agent_id: String,
    pub prompt: String,
    pub prompt_file: String,
    pub reasoning_effort: String,
    pub add_dirs: Vec<String>,
}

/// 展开受控变量。`add_dir` 单独展开为多个参数。
pub fn render_args(
    args: &[String],
    allowed_vars: &[&str],
    values: &TemplateValues,
) -> Result<Vec<String>, String> {
    let mut rendered = Vec::new();
    for arg in args {
        if arg.trim() == "{{add_dir}}" {
            rendered.extend(values.add_dirs.iter().cloned());
            continue;
        }
        let parts = parse_template(arg, allowed_vars)?;
        let mut out = String::new();
        for part in parts {
            match part {
                TemplatePart::Literal(text) => out.push_str(&text),
                TemplatePart::Var(name) => out.push_str(match name.as_str() {
                    "cwd" => &values.cwd,
                    "session_id" => &values.session_id,
                    "session_dir" => &values.session_dir,
                    "model" => &values.model,
                    "provider" => &values.provider,
                    "agent_id" => &values.agent_id,
                    "prompt" => &values.prompt,
                    "prompt_file" => &values.prompt_file,
                    "reasoning_effort" => &values.reasoning_effort,
                    _ => "",
                }),
            }
        }
        rendered.push(out);
    }
    Ok(rendered)
}

// ------------------------------------------------------------- JSON pointer

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerStep {
    Key(String),
    Index(usize),
}

/// 受限 JSON Pointer：`$` 根，`$.key`、`$["key"]` 不需要，只支持 `$.a.b[0].c`。
/// 不支持通配、表达式、负索引。
pub fn parse_pointer(pointer: &str) -> Result<Vec<PointerStep>, String> {
    if pointer.len() > 256 {
        return Err("JSON pointer is too long".into());
    }
    let Some(rest) = pointer.strip_prefix('$') else {
        return Err("JSON pointer must start with `$`".into());
    };
    let mut steps = Vec::new();
    let mut rest = rest;
    while !rest.is_empty() {
        if let Some(after_dot) = rest.strip_prefix('.') {
            let end = after_dot.find(['.', '[']).unwrap_or(after_dot.len());
            let key = &after_dot[..end];
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err(format!("invalid JSON pointer key `{key}`"));
            }
            steps.push(PointerStep::Key(key.to_string()));
            rest = &after_dot[end..];
        } else if let Some(after_open) = rest.strip_prefix('[') {
            let Some(close) = after_open.find(']') else {
                return Err("unclosed array index in JSON pointer".into());
            };
            let index = &after_open[..close];
            let parsed = index
                .parse::<usize>()
                .map_err(|_| format!("invalid array index `{index}`"))?;
            steps.push(PointerStep::Index(parsed));
            rest = &after_open[close + 1..];
        } else {
            return Err(format!("invalid JSON pointer near `{rest}`"));
        }
    }
    Ok(steps)
}

pub fn pointer_get<'a>(value: &'a Value, steps: &[PointerStep]) -> Option<&'a Value> {
    let mut current = value;
    for step in steps {
        current = match step {
            PointerStep::Key(key) => current.get(key)?,
            PointerStep::Index(index) => current.get(*index)?,
        };
    }
    Some(current)
}

pub fn pointer_string(value: &Value, pointer: &str) -> Option<String> {
    let steps = parse_pointer(pointer).ok()?;
    let found = pointer_get(value, &steps)?;
    match found {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

pub fn platform_supported(platforms: &[String]) -> bool {
    platforms.is_empty() || platforms.iter().any(|p| p == current_platform())
}

/// 版本下限/精确匹配检查（支持 `1.2.3` 与 `>=1.2.3`）。
pub fn version_satisfies(version: &str, required: &str) -> bool {
    let parse_semver = |raw: &str| -> Option<(u64, u64, u64)> {
        let token = raw.split_whitespace().next()?;
        let token = token.trim_start_matches('v');
        let mut parts = token.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts
            .next()?
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()?;
        Some((major, minor, patch))
    };
    let Some(actual) = parse_semver(version) else {
        return false;
    };
    let trimmed = required.trim();
    if let Some(min) = trimmed.strip_prefix(">=") {
        parse_semver(min).is_some_and(|min| actual >= min)
    } else if let Some(exact) = trimmed.strip_prefix('=') {
        parse_semver(exact).is_some_and(|exact| actual == exact)
    } else {
        parse_semver(trimmed).is_some_and(|required| actual >= required)
    }
}

/// 供 Catalog 转换用的权限解析。
pub fn parse_permission_names(names: &[String]) -> Vec<PermissionMode> {
    let mut modes = Vec::new();
    for name in names {
        match name.as_str() {
            "read_only" => modes.push(PermissionMode::ReadOnly),
            "workspace_write" => modes.push(PermissionMode::WorkspaceWrite),
            _ => {}
        }
    }
    if !modes.contains(&PermissionMode::ReadOnly) {
        modes.insert(0, PermissionMode::ReadOnly);
    }
    modes
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE_ACP: &str = r#"
schema = 1
id = "foocode"
name = "FooCode"
description = "Example native ACP-compatible coding agent"
protocol = "acp"
command = "foocode"
args = ["--acp"]

[discovery]
bin_names = ["foocode"]
version_args = ["--version"]
version_pattern = "foocode\\s+(\\d+\\.\\d+\\.\\d+)"
env_override = "MUXLAYER_FOOKCODE_BIN"
"#;

    const EXAMPLE_CLI: &str = r#"
schema = 1
id = "foocli"
name = "Foo CLI"
protocol = "cli"
command = "foocli"

[discovery]
bin_names = ["foocli"]
version_args = ["--version"]
version_pattern = "foocli\\s+(\\d+\\.\\d+\\.\\d+)"

[run]
args = ["run", "--format", "jsonl", "--cwd", "{{cwd}}"]
input = "stdin"
timeout_secs = 1800

[resume]
args = ["resume", "{{session_id}}", "--format", "jsonl", "--cwd", "{{cwd}}"]
input = "stdin"

[output]
format = "jsonl"
event = "$.event"
session_id = "$.session_id"
message = "$.text"
done_event = "done"
error_event = "error"
error_message = "$.message"

[exit_codes]
"0" = "ok"
"4" = "session_not_found"
"7" = "agent_error"
"#;

    #[test]
    fn parses_example_acp_manifest() {
        let manifest = parse_manifest(EXAMPLE_ACP).unwrap();
        assert_eq!(manifest.id, "foocode");
        assert_eq!(manifest.protocol, "acp");
        assert!(!manifest.supports_resume());
        assert_eq!(
            manifest.discovery_rules().env_override.as_deref(),
            Some("MUXLAYER_FOOKCODE_BIN")
        );
    }

    #[test]
    fn parses_example_cli_manifest_and_exposes_resume() {
        let manifest = parse_manifest(EXAMPLE_CLI).unwrap();
        assert!(manifest.supports_resume());
        assert_eq!(manifest.timeout_secs(), 1800);
        assert_eq!(
            pointer_string(&serde_json::json!({"text": "hi"}), "$.text").as_deref(),
            Some("hi")
        );
        assert_eq!(
            pointer_string(
                &serde_json::json!({"content":[{"text":"yo"}]}),
                "$.content[0].text"
            )
            .as_deref(),
            Some("yo")
        );
    }

    #[test]
    fn rejects_bad_manifests_with_field_level_errors() {
        for (raw, expected) in [
            ("schema = 2\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"", "schema"),
            ("schema = 1\nid=\"Bad\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"", "id"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"native\"\ncommand=\"a\"", "protocol"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"\n[run]\nargs=[]", "protocol"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"cli\"\ncommand=\"a\"\n[output]\nformat=\"text\"", "run"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"../evil\"", "command"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"\nargs=[\"{{nope}}\"]", "args"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"\nextra=1", "manifest"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"cli\"\ncommand=\"a\"\n[run]\nargs=[\"{{prompt}}\"]\ninput=\"stdin\"\n[output]\nformat=\"text\"", "run.args"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"cli\"\ncommand=\"a\"\n[run]\nargs=[\"{{prompt}}\",\"{{model}}\"]\ninput=\"arg\"\n[output]\nformat=\"jsonl\"", "run.args"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"cli\"\ncommand=\"a\"\n[run]\nargs=[\"{{session_id}}\"]\n[output]\nformat=\"text\"", "run.args"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"\n[discovery]\nbin_names=[\"../x\"]", "discovery.bin_names"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"\n[discovery]\nversion_pattern=\"(\"", "discovery.version_pattern"),
            ("schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"cli\"\ncommand=\"a\"\n[run]\nargs=[]\n[output]\nformat=\"jsonl\"\nmessage=\"text\"", "output.message"),
        ] {
            let err = parse_manifest(raw).unwrap_err();
            assert!(
                err.field.contains(expected.split('.').next().unwrap()) || err.to_string().contains(expected),
                "expected field {expected} for {raw}: got {err}"
            );
        }
    }

    #[test]
    fn templates_are_controlled_and_never_shell_expand() {
        assert!(validate_template("hello {{cwd}}", &["cwd"]).is_ok());
        assert!(validate_template("$VAR `cmd`", &["cwd"]).is_ok());
        assert!(validate_template("{{nope}}", &["cwd"]).is_err());
        assert!(validate_template("{{cwd", &["cwd"]).is_err());
        assert!(validate_template("{{cwd}} }}", &["cwd"]).is_err());
        assert!(validate_template("{{prompt}}", &["cwd"]).is_err());
        let values = TemplateValues {
            cwd: "/repo".into(),
            add_dirs: vec!["/a".into(), "/b".into()],
            ..Default::default()
        };
        let rendered = render_args(
            &["--cwd".into(), "{{cwd}}".into(), "{{add_dir}}".into()],
            &["cwd", "add_dir"],
            &values,
        )
        .unwrap();
        assert_eq!(rendered, vec!["--cwd", "/repo", "/a", "/b"]);
    }

    #[test]
    fn pointer_rejects_expressions_and_negative_indexes() {
        assert!(parse_pointer("$.a.b").is_ok());
        assert!(parse_pointer("$.a[-1]").is_err());
        assert!(parse_pointer("$.*").is_err());
        assert!(parse_pointer("a.b").is_err());
        assert!(parse_pointer("$.a[0").is_err());
    }

    #[test]
    fn version_requirements_are_checked() {
        assert!(version_satisfies("1.5.0", ">=1.2.3"));
        assert!(!version_satisfies("1.2.2", ">=1.2.3"));
        assert!(version_satisfies("1.2.3", "1.2.3"));
        assert!(!version_satisfies("unknown", "1.0.0"));
    }
    #[test]
    fn resume_requires_session_id_and_cli_rejects_protocol_permission() {
        let bad_resume = EXAMPLE_CLI.replace("resume\", \"{{session_id}}\", ", "resume\", ");
        assert_ne!(bad_resume, EXAMPLE_CLI);
        let err = parse_manifest(&bad_resume).unwrap_err();
        assert_eq!(err.field, "resume.args");
        let bad_perm = EXAMPLE_CLI.to_string()
            + "\n[capabilities]\npermission_enforcement = \"protocol_permission\"\n";
        let err = parse_manifest(&bad_perm).unwrap_err();
        assert_eq!(err.field, "capabilities.permission_enforcement");
    }
    #[test]
    fn conditional_args_event_filters_and_error_codes_validate() {
        let raw = r#"
schema = 1
id = "filtered"
name = "Filtered CLI"
protocol = "cli"
command = "filtered"
[run]
args = ["run", "{{prompt}}"]
input = "arg"
cancel_signal = "sigint"
[run.args_when]
model = ["--model", "{{model}}"]
provider = ["--provider", "{{provider}}"]
[output]
format = "jsonl"
event = "$.type"
session_id = "$.session_id"
message = "$.text"
message_event = "finished"
error_event = "session_failed"
error_message = "$.error.message"
error_code = "$.error.code"
progress_events = ["tool_call", "finished"]
[error_codes]
rate_limit = "rate_limited"
authentication = "auth_required"
[capabilities]
permission_enforcement = "agent_native"
"#;
        let manifest = parse_manifest(raw).unwrap();
        let run = manifest.run.as_ref().unwrap();
        assert_eq!(run.args_when.len(), 2);
        assert_eq!(run.cancel_signal.as_deref(), Some("sigint"));
        assert_eq!(
            manifest.error_codes.get("rate_limit").unwrap(),
            "rate_limited"
        );
        assert!(manifest
            .output
            .as_ref()
            .unwrap()
            .progress_events
            .as_ref()
            .unwrap()
            .contains(&"tool_call".to_string()));

        let bad_key = raw.replace("[run.args_when]\nmodel", "[run.args_when]\nprompt");
        assert_eq!(parse_manifest(&bad_key).unwrap_err().field, "run.args_when");
        let bad_var = raw.replace(
            "model = [\"--model\", \"{{model}}\"]",
            "model = [\"--model\", \"{{prompt}}\"]",
        );
        assert_eq!(
            parse_manifest(&bad_var).unwrap_err().field,
            "run.args_when.model"
        );
        let bad_signal = raw.replace("cancel_signal = \"sigint\"", "cancel_signal = \"sigterm\"");
        assert_eq!(
            parse_manifest(&bad_signal).unwrap_err().field,
            "run.cancel_signal"
        );
        let bad_event = raw.replace(
            "progress_events = [\"tool_call\", \"finished\"]",
            "progress_events = [\"$bad\"]",
        );
        assert_eq!(
            parse_manifest(&bad_event).unwrap_err().field,
            "output.progress_events"
        );
        let bad_code = raw.replace("rate_limit = \"rate_limited\"", "rate_limit = \"\"");
        assert_eq!(parse_manifest(&bad_code).unwrap_err().field, "error_codes");
        let acp = "schema = 1\nid=\"a\"\nname=\"A\"\nprotocol=\"acp\"\ncommand=\"a\"\n[error_codes]\nx=\"y\"\n";
        assert_eq!(parse_manifest(acp).unwrap_err().field, "protocol");
    }

    #[test]
    fn bundled_codeleveler_manifest_uses_safe_argv_and_permission_modes() {
        let manifest = parse_manifest(include_str!("manifests/codeleveler.toml")).unwrap();
        assert_eq!(manifest.id, "codeleveler");
        assert_eq!(manifest.aliases, vec!["leveler"]);
        let run = manifest.run.as_ref().unwrap();
        assert_eq!(run.input.as_deref(), Some("arg"));
        // 提示词走 0600 prompt file，不进入 argv。
        assert!(run.args.contains(&"{{prompt_file}}".to_string()));
        assert!(!run.args.iter().any(|arg| arg.contains("{{prompt}}")));
        assert!(run.args.contains(&"--deny-network".to_string()));
        assert!(!run.args.iter().any(|arg| arg.contains("{{model}}")));
        assert!(run.args_when.contains_key("model"));
        let read_only = run.args_by_permission.get("read_only").unwrap();
        assert!(read_only.contains(&"--collaboration".to_string()));
        assert!(read_only.contains(&"plan".to_string()));
        let write = run.args_by_permission.get("workspace_write").unwrap();
        assert!(write.contains(&"chat".to_string()));
        assert!(write.contains(&"--approval-channel".to_string()));
        assert!(manifest.supports_resume());
        assert!(manifest
            .resume
            .as_ref()
            .unwrap()
            .args
            .contains(&"{{prompt_file}}".to_string()));
        let approvals = manifest.approvals.as_ref().unwrap();
        assert_eq!(approvals.request_event, "approval_request");
        let output = manifest.output.as_ref().unwrap();
        assert_eq!(output.message_event.as_deref(), Some("finished"));
        assert_eq!(output.error_event.as_deref(), Some("session_failed"));
        assert_eq!(output.provider.as_deref(), Some("$.provider"));
        let caps = manifest.capabilities.as_ref().unwrap();
        assert_eq!(caps.permission_enforcement.as_deref(), Some("agent_native"));
        assert!(caps.workspace_write);
        assert!(caps.permission_request);
        assert!(caps.steer);
        let control = manifest.control.as_ref().unwrap();
        assert_eq!(control.channel, "stdin_jsonl");
        assert_eq!(control.steer_event.as_deref(), Some("steer"));
        assert!(run.args.contains(&"--control-channel".to_string()));
        assert!(manifest
            .resume
            .as_ref()
            .unwrap()
            .args
            .contains(&"--control-channel".to_string()));
        // Read-only resume must also use the JSONL approval channel so stdin
        // never blocks on an interactive prompt.
        assert!(manifest
            .resume
            .as_ref()
            .unwrap()
            .args_by_permission
            .get("read_only")
            .unwrap()
            .contains(&"--approval-channel".to_string()));
    }

    fn control_manifest(control: &str, caps: &str, args: &str) -> String {
        format!(
            r#"
schema = 1
id = "controlled"
name = "Controlled CLI"
protocol = "cli"
command = "controlled"
[run]
args = {args}
input = "arg"
{control}
[output]
format = "jsonl"
event = "$.type"
[capabilities]
permission_enforcement = "agent_native"
{caps}
"#
        )
    }

    #[test]
    fn control_channel_requires_prompt_file_and_output_jsonl() {
        let valid = control_manifest(
            "[control]\nchannel = \"stdin_jsonl\"\n",
            "steer = true\n",
            "[\"run\", \"--task-file\", \"{{prompt_file}}\"]",
        );
        let manifest = parse_manifest(&valid).unwrap();
        assert!(manifest.control.is_some());
        // Prompt from stdin competes with control lines.
        let stdin_prompt = r#"
schema = 1
id = "controlled"
name = "Controlled CLI"
protocol = "cli"
command = "controlled"
[run]
args = ["run"]
input = "stdin"
[control]
channel = "stdin_jsonl"
[output]
format = "jsonl"
event = "$.type"
"#;
        assert_eq!(
            parse_manifest(stdin_prompt).unwrap_err().field,
            "control.channel"
        );
        // Steer cannot be advertised without a control channel.
        let no_control = control_manifest(
            "",
            "steer = true\n",
            "[\"run\", \"--task-file\", \"{{prompt_file}}\"]",
        );
        assert_eq!(
            parse_manifest(&no_control).unwrap_err().field,
            "capabilities.steer"
        );
        // Unknown channels and event names are rejected.
        let bad_channel = control_manifest(
            "[control]\nchannel = \"stdio\"\n",
            "",
            "[\"run\", \"--task-file\", \"{{prompt_file}}\"]",
        );
        assert_eq!(
            parse_manifest(&bad_channel).unwrap_err().field,
            "control.channel"
        );
        let bad_event = control_manifest(
            "[control]\nchannel = \"stdin_jsonl\"\nsteer_event = \"steer\\n\"\n",
            "",
            "[\"run\", \"--task-file\", \"{{prompt_file}}\"]",
        );
        assert_eq!(
            parse_manifest(&bad_event).unwrap_err().field,
            "control.steer_event"
        );
    }
}
