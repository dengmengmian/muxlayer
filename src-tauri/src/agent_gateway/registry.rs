//! 统一动态 Agent Registry：分层来源、Manifest 校验、信任/启停、自动发现、
//! 能力解析（Declared/Negotiated/Observed → Effective）与 Adapter 工厂解析。
//!
//! 所有入口（MCP / CLI / Desktop / IPC）共享同一个 Registry；新增 Agent 只需
//! 放入 Manifest / ACP Registry 缓存，不修改源码、不重编译。
use super::discovery::{self, DiscoveryResult, DiscoveryStatus};
use super::manifest::{
    self, AgentManifest, CatalogEntry, CatalogFile, DiscoveryRules, HintCapabilities, ManifestError,
};
use super::protocol::*;
use super::store::TaskStore;
use super::{
    acp::AcpFactory, claude::ClaudeFactory, cli_runner::CliRunnerFactory, codex::CodexFactory,
    pi_rpc::PiRpcFactory,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

pub const BUNDLED_CATALOG: &str = include_str!("catalog/agents.toml");
/// Bundled declarative manifests (schema = 1), loaded at the same bundled
/// priority as the catalog but through the normal manifest pipeline.
pub const BUNDLED_MANIFESTS: &[(&str, &str)] = &[(
    "codeleveler.toml",
    include_str!("manifests/codeleveler.toml"),
)];
pub const ACP_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
pub const MANIFEST_MAX_BYTES: usize = 1024 * 1024;
pub const ACP_REGISTRY_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_RECURSION_DEPTH: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterKind {
    NativeClaude,
    NativeCodex,
    NativePi,
    Acp,
    DeclarativeCli,
    Unavailable,
}

impl AdapterKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NativeClaude => "native-claude",
            Self::NativeCodex => "native-codex",
            Self::NativePi => "native-pi-rpc",
            Self::Acp => "acp",
            Self::DeclarativeCli => "declarative-cli",
            Self::Unavailable => "unavailable",
        }
    }
    pub fn parse_adapter(raw: &str) -> Self {
        match raw {
            "native-claude" => Self::NativeClaude,
            "native-codex" => Self::NativeCodex,
            "native-pi-rpc" => Self::NativePi,
            "acp" => Self::Acp,
            "declarative-cli" => Self::DeclarativeCli,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub aliases: Vec<String>,
    /// "native" | "acp" | "cli"
    pub protocol: String,
    pub adapter: AdapterKind,
    /// "bundled" | "acp-registry" | "user" | "project"
    pub source: String,
    pub source_path: Option<PathBuf>,
    pub sha256: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub discovery: DiscoveryRules,
    pub permissions: Vec<PermissionMode>,
    pub declared: AgentCapabilities,
    pub manifest: Option<AgentManifest>,
    pub icon: String,
    pub website: String,
    pub install_hint: String,
    pub note: String,
    pub platforms: Vec<String>,
    pub required_version: Option<String>,
    pub version_hint: Option<String>,
    /// ACP Registry 为当前平台二进制发布的 sha256；运行前必须与本地可执行文件一致。
    pub expected_executable_sha256: Option<String>,
}

impl AgentDefinition {
    fn is_bundled(&self) -> bool {
        self.source == "bundled"
    }
    fn permission_enforcement(&self) -> Option<&str> {
        self.manifest
            .as_ref()
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.permission_enforcement.as_deref())
    }
    fn manifest_uses_var(&self, var: &str) -> bool {
        let Some(manifest) = &self.manifest else {
            return false;
        };
        let needle = format!("{{{{{var}}}}}");
        let uses = |section: &super::manifest::RunSection| {
            section.args.iter().any(|a| a.contains(&needle)) || section.args_when.contains_key(var)
        };
        let in_args = manifest.args.iter().any(|a| a.contains(&needle));
        let in_run = manifest.run.as_ref().is_some_and(uses);
        let in_resume = manifest.resume.as_ref().is_some_and(uses);
        in_args || in_run || in_resume
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RegistryErrorInfo {
    pub code: String,
    pub source: String,
    pub file: Option<String>,
    pub field: String,
    pub message: String,
}

impl RegistryErrorInfo {
    fn new(
        code: &str,
        source: &str,
        file: Option<&str>,
        field: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.to_string(),
            source: source.to_string(),
            file: file.map(str::to_string),
            field: field.to_string(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RegistryRefreshReport {
    pub revision: u64,
    pub agents: Vec<AgentDescriptor>,
    pub errors: Vec<RegistryErrorInfo>,
    pub discovered: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ManifestImportResult {
    pub id: String,
    pub path: String,
    pub sha256: String,
    pub updated: bool,
    pub needs_trust: bool,
    pub descriptor: AgentDescriptor,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ManifestValidation {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub adapter: String,
    pub supports_resume: bool,
    pub read_only: bool,
    pub args_count: u32,
    /// Trust preview: the exact executable and base argv the manifest will run.
    pub command: String,
    pub args: Vec<String>,
    /// Additional argv templates from `[run]` / `[resume]` (variables are substituted at run time).
    pub run_args: Vec<String>,
    pub resume_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct AgentInspect {
    pub descriptor: AgentDescriptor,
    pub source_path: Option<String>,
    pub sha256: Option<String>,
    pub manifest_toml: Option<String>,
    pub note: String,
    pub errors: Vec<RegistryErrorInfo>,
    pub profiles: Vec<AgentProfileSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct AcpRegistryReport {
    pub version: String,
    pub entries: u32,
    pub converted: u32,
    pub skipped: u32,
    pub sha256: String,
    pub source: String,
    pub errors: Vec<RegistryErrorInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CatalogRollbackReport {
    pub rolled_back: bool,
    pub revision: u64,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct AgentView {
    pub definition: AgentDefinition,
    pub trusted: bool,
    pub enabled: bool,
    pub discovery: DiscoveryResult,
    pub negotiated: Option<NegotiatedCaps>,
}

#[derive(Debug, Clone)]
pub struct ResolvedAgent {
    pub canonical_id: String,
    pub descriptor: AgentDescriptor,
    pub installation_id: Option<String>,
    pub adapter_id: String,
    pub capabilities: AgentCapabilities,
    pub executable: PathBuf,
}

/// 服务通过这个接口访问 Agent 来源（静态工厂测试 or 动态 Registry）。
pub trait AgentProvider: Send + Sync {
    fn list(&self) -> Vec<AgentDescriptor>;
    fn resolve_agent(
        &self,
        requested: &str,
        permission: PermissionMode,
        model: Option<&str>,
        provider: Option<&str>,
        reasoning_effort: Option<&str>,
    ) -> Result<ResolvedAgent, AgentError>;
    fn build_factory(
        &self,
        canonical_id: &str,
        options: &RunOptions,
    ) -> Result<Arc<dyn AdapterFactory>, AgentError>;
    fn profiles(&self) -> Vec<AgentProfile> {
        Vec::new()
    }
    fn resolve_profile(&self, profile_id: &str) -> Option<AgentProfile> {
        self.profiles().into_iter().find(|p| p.id == profile_id)
    }
    fn canonical_id(&self, requested: &str) -> Option<String> {
        let id = self
            .resolve_agent(requested, PermissionMode::ReadOnly, None, None, None)
            .ok()?;
        Some(id.canonical_id)
    }
    fn default_timeout_secs(&self, _agent_id: &str) -> Option<u64> {
        None
    }
}

struct RegistryInner {
    revision: u64,
    generation: u64,
    definitions: Vec<AgentDefinition>,
    by_id: HashMap<String, usize>,
    aliases: HashMap<String, String>,
    alias_conflicts: HashMap<String, Vec<String>>,
    errors: Vec<RegistryErrorInfo>,
    discovery: HashMap<String, DiscoveryResult>,
    states: HashMap<String, RegistryAgentState>,
    profiles: Vec<AgentProfile>,
    workspace: Option<PathBuf>,
    acp_meta: Option<AcpCacheMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct AcpCacheMeta {
    source: String,
    fetched_at: String,
    sha256: String,
    version: String,
}

pub struct RegistryRuntime {
    data_dir: PathBuf,
    store: Arc<dyn TaskStore>,
    inner: RwLock<RegistryInner>,
    negotiated: Arc<Mutex<HashMap<String, NegotiatedCaps>>>,
    overrides: RwLock<HashMap<String, PathBuf>>,
    factory_cache: Mutex<HashMap<String, Arc<dyn AdapterFactory>>>,
    revision: std::sync::atomic::AtomicU64,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    super::workspace::sha256_file(path)
}

fn short_hash(text: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn manifest_error(error: ManifestError) -> AgentError {
    AgentError::new(error.code(), format!("{}: {}", error.field, error.message))
}

fn internal(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Storage, message)
}

fn declared_caps(hints: Option<&HintCapabilities>) -> AgentCapabilities {
    let Some(hints) = hints else {
        return AgentCapabilities::default();
    };
    AgentCapabilities {
        steer: hints.steer,
        stream_events: hints.stream_events,
        structured_output: hints.structured_output,
        model_selection: hints.model_selection,
        provider_selection: hints.provider_selection,
        reasoning_effort: hints.reasoning_effort,
        permission_request: hints.permission_request,
        ..AgentCapabilities::default()
    }
}

fn catalog_definition(entry: &CatalogEntry) -> Result<AgentDefinition, ManifestError> {
    let adapter = match entry.protocol.as_str() {
        "native" => AdapterKind::parse_adapter(entry.adapter.as_deref().unwrap_or("")),
        "acp" => AdapterKind::Acp,
        other => {
            return Err(ManifestError {
                field: "protocol".into(),
                message: format!("unsupported catalog protocol `{other}`"),
            })
        }
    };
    let manifest = if entry.protocol == "acp" {
        let synthesized = AgentManifest {
            schema: 1,
            id: entry.id.clone(),
            name: entry.name.clone(),
            description: entry.description.clone(),
            protocol: "acp".into(),
            command: entry.command.clone(),
            args: entry.args.clone(),
            aliases: vec![],
            vendor: entry.vendor.clone(),
            website: entry.website.clone(),
            license: String::new(),
            icon: entry.icon.clone(),
            platforms: vec![],
            required_version: None,
            discovery: entry.discovery.clone(),
            acp: Some(manifest::AcpSection {
                protocol_version: Some(1),
                env: None,
            }),
            run: None,
            resume: None,
            output: None,
            exit_codes: BTreeMap::new(),
            error_codes: BTreeMap::new(),
            env: None,
            limits: manifest::LimitsSection::default(),
            capabilities: None,
            approvals: None,
            control: None,
        };
        manifest::validate_manifest(&synthesized)?;
        Some(synthesized)
    } else {
        None
    };
    let discovery_rules = if entry.protocol == "acp" {
        manifest
            .as_ref()
            .map(|m| m.discovery_rules())
            .unwrap_or_default()
    } else {
        let mut rules = DiscoveryRules::from_section(entry.discovery.as_ref());
        if rules.bin_names.is_empty() {
            if let Some(name) = manifest::command_name(&entry.command) {
                rules.bin_names.push(name);
            }
        }
        rules
    };
    Ok(AgentDefinition {
        id: entry.id.clone(),
        name: entry.name.clone(),
        description: entry.description.clone(),
        aliases: entry.aliases.clone(),
        protocol: entry.protocol.clone(),
        adapter,
        source: "bundled".into(),
        source_path: None,
        sha256: None,
        command: entry.command.clone(),
        args: entry.args.clone(),
        discovery: discovery_rules,
        permissions: vec![PermissionMode::ReadOnly],
        declared: declared_caps(entry.capabilities.as_ref()),
        manifest,
        icon: entry.icon.clone(),
        website: entry.website.clone(),
        install_hint: entry.install_hint.clone(),
        note: entry.note.clone(),
        platforms: vec![],
        required_version: None,
        version_hint: None,
        expected_executable_sha256: None,
    })
}

fn manifest_definition(
    manifest: AgentManifest,
    source: &str,
    source_path: Option<PathBuf>,
    sha256: Option<String>,
) -> AgentDefinition {
    let adapter = if manifest.protocol == "cli" {
        AdapterKind::DeclarativeCli
    } else {
        AdapterKind::Acp
    };
    let declared = declared_caps(manifest.capabilities.as_ref());
    let icon = manifest.icon.clone();
    let website = manifest.website.clone();
    let platforms = manifest.platforms.clone();
    let required_version = manifest.required_version.clone();
    let discovery = manifest.discovery_rules();
    AgentDefinition {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        description: manifest.description.clone(),
        aliases: manifest.aliases.clone(),
        protocol: manifest.protocol.clone(),
        adapter,
        source: source.to_string(),
        source_path,
        sha256,
        command: manifest.command.clone(),
        args: manifest.args.clone(),
        discovery,
        permissions: vec![PermissionMode::ReadOnly],
        declared,
        manifest: Some(manifest),
        icon,
        website,
        install_hint: String::new(),
        note: String::new(),
        platforms,
        required_version,
        version_hint: None,
        expected_executable_sha256: None,
    }
}

fn current_acp_platform_key() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "darwin-aarch64"
    }
    #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
    {
        "darwin-x86_64"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "linux-aarch64"
    }
    #[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
    {
        "linux-x86_64"
    }
    #[cfg(target_os = "windows")]
    {
        "windows-x86_64"
    }
}

fn acp_platform_to_manifest_platform(key: &str) -> &'static str {
    if key.starts_with("darwin") {
        "macos"
    } else if key.starts_with("windows") {
        "windows"
    } else {
        "linux"
    }
}

fn bin_from_package(package: &str) -> Option<String> {
    // "@scope/name@1.2.3" -> "name"; "name@1.2.3" -> "name"
    let without_scope_sep = package.rsplit('/').next().unwrap_or(package);
    let name = without_scope_sep.split('@').next().unwrap_or("");
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+')))
    .then(|| name.to_string())
}

fn acp_entry_definition(
    entry: &Value,
    cache_path: &Path,
) -> Result<Option<AgentDefinition>, ManifestError> {
    let Some(id) = entry.get("id").and_then(Value::as_str) else {
        return Err(ManifestError {
            field: "id".into(),
            message: "registry entry has no id".into(),
        });
    };
    manifest::validate_id(id, "id")?;
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(id)
        .to_string();
    let version = entry
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);
    let description = entry
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let website = entry
        .get("website")
        .and_then(Value::as_str)
        .or_else(|| entry.get("repository").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let distribution = entry.get("distribution").cloned().unwrap_or(Value::Null);
    let platform_key = current_acp_platform_key();
    let mut command = String::new();
    let mut args: Vec<String> = Vec::new();
    let mut platforms: Vec<String> = Vec::new();
    let mut note = String::new();
    let mut expected_sha256: Option<String> = None;

    if let Some(binary) = distribution.get("binary").and_then(Value::as_object) {
        if let Some(platform_entry) = binary.get(platform_key) {
            let cmd = platform_entry
                .get("cmd")
                .and_then(Value::as_str)
                .unwrap_or("");
            let basename = Path::new(cmd)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if !basename.is_empty() {
                command = basename;
            }
            args = platform_entry
                .get("args")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            match platform_entry.get("sha256").and_then(Value::as_str) {
                Some(sha) if is_sha256_hex(sha) => {
                    expected_sha256 = Some(sha.to_ascii_lowercase());
                    note = format!("ACP Registry binary sha256: {sha} (verified before every run)");
                }
                Some(sha) => {
                    return Err(ManifestError {
                        field: "distribution.binary.sha256".into(),
                        message: format!(
                            "registry sha256 `{sha}` is not a 64-character hex digest; refusing an unverifiable binary"
                        ),
                    });
                }
                None => {
                    return Err(ManifestError {
                        field: "distribution.binary.sha256".into(),
                        message: "registry entry publishes no sha256 for this platform binary; refusing an unverifiable binary".into(),
                    });
                }
            }
        } else if let Some((other_platform, _)) = binary.iter().next() {
            // 当前平台没有 distribution：仍展示为 unsupported_platform。
            platforms.push(acp_platform_to_manifest_platform(other_platform).to_string());
            if let Some(cmd) = binary
                .values()
                .find_map(|p| p.get("cmd").and_then(Value::as_str))
            {
                command = Path::new(cmd)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
            }
            args = binary
                .values()
                .find_map(|p| p.get("args").and_then(Value::as_array))
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            note = format!(
                "No release for the current platform ({platform_key}); available for {other_platform}."
            );
        }
    } else if let Some(npx) = distribution.get("npx") {
        let package = npx.get("package").and_then(Value::as_str).unwrap_or("");
        if let Some(bin) = bin_from_package(package) {
            command = bin;
            args = npx
                .get("args")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            note = format!(
                "Registry distributes `{package}` via npx. MuxLayer never runs npx/uvx automatically; install the package yourself, then refresh discovery."
            );
        }
    } else if let Some(uvx) = distribution.get("uvx") {
        let package = uvx.get("package").and_then(Value::as_str).unwrap_or("");
        if let Some(bin) = bin_from_package(package) {
            command = bin;
            args = uvx
                .get("args")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            note = format!(
                "Registry distributes `{package}` via uvx. MuxLayer never runs npx/uvx automatically; install the package yourself, then refresh discovery."
            );
        }
    }
    if command.is_empty() {
        return Ok(None);
    }
    let discovery = manifest::DiscoverySection {
        bin_names: vec![command.clone()],
        env_override: None,
        version_args: vec![],
        version_pattern: None,
        probe_timeout_secs: None,
    };
    let synthesized = AgentManifest {
        schema: 1,
        id: id.to_string(),
        name,
        description,
        protocol: "acp".into(),
        command: command.clone(),
        args,
        aliases: vec![],
        vendor: entry
            .get("authors")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        website,
        license: entry
            .get("license")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        icon: String::new(),
        platforms,
        required_version: None,
        discovery: Some(discovery),
        acp: Some(manifest::AcpSection {
            protocol_version: Some(1),
            env: None,
        }),
        run: None,
        resume: None,
        output: None,
        exit_codes: BTreeMap::new(),
        error_codes: BTreeMap::new(),
        env: None,
        limits: manifest::LimitsSection::default(),
        capabilities: None,
        approvals: None,
        control: None,
    };
    manifest::validate_manifest(&synthesized)?;
    let canonical_entry = serde_json::to_string(entry).unwrap_or_default();
    let mut definition = manifest_definition(
        synthesized,
        "acp-registry",
        Some(cache_path.to_path_buf()),
        Some(sha256_hex(canonical_entry.as_bytes())),
    );
    definition.version_hint = version;
    definition.note = note;
    definition.expected_executable_sha256 = expected_sha256;
    Ok(Some(definition))
}

fn read_limited(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let metadata =
        std::fs::metadata(path).map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    if metadata.len() > max as u64 {
        return Err(format!("{} exceeds {max} bytes", path.display()));
    }
    std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn load_manifest_dir(
    dir: &Path,
    source: &str,
    errors: &mut Vec<RegistryErrorInfo>,
) -> Vec<AgentDefinition> {
    let mut definitions = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return definitions;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.extension().and_then(|e| e.to_str()) == Some("toml")
                && path.file_name().and_then(|n| n.to_str()) != Some("profiles.toml")
        })
        .collect();
    files.sort();
    for file in files {
        let file_name = file
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string);
        let bytes = match read_limited(&file, MANIFEST_MAX_BYTES) {
            Ok(bytes) => bytes,
            Err(message) => {
                errors.push(RegistryErrorInfo::new(
                    "manifest_invalid",
                    source,
                    file_name.as_deref(),
                    "file",
                    message,
                ));
                continue;
            }
        };
        let raw = match String::from_utf8(bytes.clone()) {
            Ok(raw) => raw,
            Err(_) => {
                errors.push(RegistryErrorInfo::new(
                    "manifest_invalid",
                    source,
                    file_name.as_deref(),
                    "file",
                    "manifest is not valid UTF-8",
                ));
                continue;
            }
        };
        match manifest::parse_manifest(&raw) {
            Ok(manifest) => {
                let sha = sha256_hex(&bytes);
                definitions.push(manifest_definition(
                    manifest,
                    source,
                    Some(file.clone()),
                    Some(sha),
                ));
            }
            Err(error) => {
                errors.push(RegistryErrorInfo::new(
                    error.code().as_str(),
                    source,
                    file_name.as_deref(),
                    &error.field,
                    error.message,
                ));
            }
        }
    }
    definitions
}

fn load_profiles(data_dir: &Path, errors: &mut Vec<RegistryErrorInfo>) -> Vec<AgentProfile> {
    let path = data_dir.join("agents").join("profiles.toml");
    let Ok(bytes) = read_limited(&path, MANIFEST_MAX_BYTES) else {
        return Vec::new();
    };
    let Ok(raw) = String::from_utf8(bytes) else {
        errors.push(RegistryErrorInfo::new(
            "manifest_invalid",
            "profiles",
            Some("profiles.toml"),
            "file",
            "profiles.toml is not valid UTF-8",
        ));
        return Vec::new();
    };
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ProfilesFile {
        schema: u32,
        #[serde(default)]
        profile: Vec<AgentProfile>,
    }
    let parsed: ProfilesFile = match toml::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(error) => {
            errors.push(RegistryErrorInfo::new(
                "manifest_invalid",
                "profiles",
                Some("profiles.toml"),
                "profiles",
                error
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or("invalid TOML")
                    .to_string(),
            ));
            return Vec::new();
        }
    };
    if parsed.schema != 1 {
        errors.push(RegistryErrorInfo::new(
            "manifest_invalid",
            "profiles",
            Some("profiles.toml"),
            "schema",
            format!("unsupported profiles schema {}", parsed.schema),
        ));
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut profiles = Vec::new();
    for profile in parsed.profile {
        if manifest::validate_id(&profile.id, "profile.id").is_err() {
            errors.push(RegistryErrorInfo::new(
                "manifest_invalid",
                "profiles",
                Some("profiles.toml"),
                "profile.id",
                format!("invalid profile id `{}`", profile.id),
            ));
            continue;
        }
        if profile.agent.trim().is_empty() {
            errors.push(RegistryErrorInfo::new(
                "manifest_invalid",
                "profiles",
                Some("profiles.toml"),
                "profile.agent",
                format!("profile `{}` has no agent", profile.id),
            ));
            continue;
        }
        if !seen.insert(profile.id.clone()) {
            errors.push(RegistryErrorInfo::new(
                "duplicate_profile_id",
                "profiles",
                Some("profiles.toml"),
                "profile.id",
                format!("duplicate profile id `{}`", profile.id),
            ));
            continue;
        }
        profiles.push(profile);
    }
    profiles
}

impl RegistryRuntime {
    pub fn new(data_dir: PathBuf, store: Arc<dyn TaskStore>) -> Result<Arc<Self>, AgentError> {
        let overrides = super::settings::load_agent_overrides(&data_dir).unwrap_or_default();
        let registry = Arc::new(Self {
            data_dir,
            store,
            inner: RwLock::new(RegistryInner {
                revision: 0,
                generation: 0,
                definitions: vec![],
                by_id: HashMap::new(),
                aliases: HashMap::new(),
                alias_conflicts: HashMap::new(),
                errors: vec![],
                discovery: HashMap::new(),
                states: HashMap::new(),
                profiles: vec![],
                workspace: None,
                acp_meta: None,
            }),
            negotiated: Arc::new(Mutex::new(HashMap::new())),
            overrides: RwLock::new(overrides),
            factory_cache: Mutex::new(HashMap::new()),
            revision: 0.into(),
        });
        let states: HashMap<String, RegistryAgentState> = registry
            .store
            .registry_states()
            .unwrap_or_default()
            .into_iter()
            .map(|state| (state.agent_id.clone(), state))
            .collect();
        let cached: HashMap<String, DiscoveryResult> = registry
            .store
            .discovery_cache()
            .unwrap_or_default()
            .into_iter()
            .map(|record| {
                let status = DiscoveryStatus::parse(&record.status);
                (
                    record.agent_id,
                    DiscoveryResult {
                        status,
                        executable: record.path.map(PathBuf::from),
                        realpath: record.realpath.map(PathBuf::from),
                        version: record.version,
                        source: record.source,
                        error: record.error,
                        executable_sha256: record.executable_sha256,
                    },
                )
            })
            .collect();
        {
            let mut inner = registry.inner.write().unwrap();
            inner.states = states;
            inner.discovery = cached;
        }
        registry.reload_definitions()?;
        Ok(registry)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn agents_dir(&self) -> PathBuf {
        self.data_dir.join("agents")
    }

    fn cache_dir(&self) -> PathBuf {
        self.agents_dir().join("cache")
    }

    fn acp_cache_path(&self) -> PathBuf {
        self.cache_dir().join("acp-registry.json")
    }

    fn acp_prev_path(&self) -> PathBuf {
        self.cache_dir().join("acp-registry.prev.json")
    }

    fn acp_meta_path(&self) -> PathBuf {
        self.cache_dir().join("acp-registry.meta.json")
    }

    fn acp_prev_meta_path(&self) -> PathBuf {
        self.cache_dir().join("acp-registry.prev.meta.json")
    }

    /// 重新从磁盘 / 缓存加载定义（不执行任何探针）。
    pub fn reload_definitions(&self) -> Result<(), AgentError> {
        let workspace = self.inner.read().unwrap().workspace.clone();
        self.reload_definitions_for(workspace.as_deref())
    }

    fn reload_definitions_for(&self, workspace: Option<&Path>) -> Result<(), AgentError> {
        let mut errors = Vec::new();
        let mut definitions: Vec<AgentDefinition> = Vec::new();

        // 1) bundled catalog
        match manifest::parse_catalog(BUNDLED_CATALOG) {
            Ok(CatalogFile { agent, .. }) => {
                for entry in &agent {
                    match catalog_definition(entry) {
                        Ok(definition) => definitions.push(definition),
                        Err(error) => errors.push(RegistryErrorInfo::new(
                            error.code().as_str(),
                            "bundled",
                            None,
                            &error.field,
                            format!("catalog entry `{}`: {}", entry.id, error.message),
                        )),
                    }
                }
            }
            Err(error) => errors.push(RegistryErrorInfo::new(
                error.code().as_str(),
                "bundled",
                None,
                &error.field,
                format!("bundled catalog is invalid: {}", error.message),
            )),
        }
        for (file_name, raw) in BUNDLED_MANIFESTS {
            match manifest::parse_manifest(raw) {
                Ok(manifest) => {
                    let sha = sha256_hex(raw.as_bytes());
                    definitions.push(manifest_definition(manifest, "bundled", None, Some(sha)));
                }
                Err(error) => errors.push(RegistryErrorInfo::new(
                    error.code().as_str(),
                    "bundled",
                    Some(file_name),
                    &error.field,
                    error.message,
                )),
            }
        }

        // 2) ACP Registry cache（accepted only if it parses; old cache stays on failure）
        let cache_path = self.acp_cache_path();
        let mut acp_meta = None;
        if cache_path.is_file() {
            if let Ok(meta_bytes) = read_limited(&self.acp_meta_path(), MANIFEST_MAX_BYTES) {
                acp_meta = serde_json::from_slice::<AcpCacheMeta>(&meta_bytes).ok();
            }
            match read_limited(&cache_path, ACP_REGISTRY_MAX_BYTES) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    match parse_acp_registry(&text) {
                        Ok((version, agents)) => {
                            let mut skipped = 0;
                            for entry in &agents {
                                match acp_entry_definition(entry, &cache_path) {
                                    Ok(Some(definition)) => {
                                        definitions.push(definition);
                                    }
                                    Ok(None) => skipped += 1,
                                    Err(error) => {
                                        skipped += 1;
                                        errors.push(RegistryErrorInfo::new(
                                            error.code().as_str(),
                                            "acp-registry",
                                            Some("acp-registry.json"),
                                            &error.field,
                                            error.message,
                                        ));
                                    }
                                }
                            }
                            if acp_meta.is_none() {
                                acp_meta = Some(AcpCacheMeta {
                                    source: "cache".into(),
                                    fetched_at: String::new(),
                                    sha256: sha256_hex(&bytes),
                                    version,
                                });
                            }
                            let _ = skipped;
                        }
                        Err(error) => errors.push(RegistryErrorInfo::new(
                            "manifest_invalid",
                            "acp-registry",
                            Some("acp-registry.json"),
                            "registry",
                            error,
                        )),
                    }
                }
                Err(message) => errors.push(RegistryErrorInfo::new(
                    "manifest_invalid",
                    "acp-registry",
                    Some("acp-registry.json"),
                    "file",
                    message,
                )),
            }
        }

        // 3) user manifests
        let user_defs = load_manifest_dir(&self.agents_dir(), "user", &mut errors);
        // 4) project manifests (explicitly selected workspace only; default untrusted)
        let project_defs = match workspace {
            Some(workspace) => load_manifest_dir(
                &workspace.join(".muxlayer").join("agents"),
                "project",
                &mut errors,
            ),
            None => Vec::new(),
        };
        let profiles = load_profiles(&self.data_dir, &mut errors);

        // 分层合并：bundled < acp-registry < user < project。同层重复保留先加载者。
        let mut merged: Vec<AgentDefinition> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for definition in definitions.into_iter().chain(user_defs).chain(project_defs) {
            if let Some(existing) = index.get(&definition.id) {
                let previous = &merged[*existing];
                if previous.source == "bundled" {
                    errors.push(RegistryErrorInfo::new(
                        "reserved_bundled_id",
                        &definition.source,
                        definition
                            .source_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str()),
                        "id",
                        format!(
                            "agent id `{}` is reserved by the bundled catalog; the bundled definition is kept",
                            definition.id
                        ),
                    ));
                    continue;
                }
                if previous.source == definition.source {
                    errors.push(RegistryErrorInfo::new(
                        "duplicate_agent_id",
                        &definition.source,
                        definition
                            .source_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str()),
                        "id",
                        format!(
                            "duplicate agent id `{}`; the first loaded definition is kept",
                            definition.id
                        ),
                    ));
                    continue;
                }
                merged[*existing] = definition;
            } else {
                index.insert(definition.id.clone(), merged.len());
                merged.push(definition);
            }
        }
        merged.sort_by(|a, b| a.id.cmp(&b.id));
        let by_id: HashMap<String, usize> = merged
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id.clone(), i))
            .collect();

        // 别名解析（歧义不解析，记录冲突）。
        let mut alias_map: HashMap<String, Vec<String>> = HashMap::new();
        for definition in &merged {
            for alias in &definition.aliases {
                alias_map
                    .entry(alias.clone())
                    .or_default()
                    .push(definition.id.clone());
            }
        }
        let mut aliases = HashMap::new();
        let mut alias_conflicts = HashMap::new();
        for (alias, targets) in alias_map {
            let mut unique: Vec<String> = targets;
            unique.sort();
            unique.dedup();
            if by_id.contains_key(&alias) {
                errors.push(RegistryErrorInfo::new(
                    "registry_conflict",
                    "registry",
                    None,
                    "aliases",
                    format!(
                        "alias `{alias}` is also an agent id; the alias will not resolve to avoid ambiguity"
                    ),
                ));
                alias_conflicts.insert(alias, unique);
                continue;
            }
            if unique.len() == 1 {
                aliases.insert(alias, unique[0].clone());
            } else {
                errors.push(RegistryErrorInfo::new(
                    "registry_conflict",
                    "registry",
                    None,
                    "aliases",
                    format!(
                        "alias `{alias}` is claimed by multiple agents ({}) and will not resolve",
                        unique.join(", ")
                    ),
                ));
                alias_conflicts.insert(alias, unique);
            }
        }

        // 信任/启停状态也来自共享数据库：Desktop 或另一个进程写入后，
        // 运行中的服务必须在下一次 refresh 时看到（否则新导入的 Agent 仍被判 untrusted）。
        let states: HashMap<String, RegistryAgentState> = self
            .store
            .registry_states()
            .unwrap_or_default()
            .into_iter()
            .map(|state| (state.agent_id.clone(), state))
            .collect();
        let mut inner = self.inner.write().unwrap();
        inner.definitions = merged;
        inner.by_id = by_id;
        inner.aliases = aliases;
        inner.alias_conflicts = alias_conflicts;
        inner.errors = errors;
        inner.profiles = profiles;
        inner.acp_meta = acp_meta;
        inner.states = states;
        inner.generation = inner.generation.wrapping_add(1);
        let revision = self
            .revision
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        inner.revision = revision;
        self.factory_cache.lock().unwrap().clear();
        // 定义/可执行路径可能已变化，旧的协商结果不能继续沿用。
        self.negotiated.lock().unwrap().clear();
        Ok(())
    }

    /// 重新加载定义 + 自动发现（带缓存/信任/隔离/并发上限）。
    pub async fn refresh(&self) -> Result<RegistryRefreshReport, AgentError> {
        self.reload_definitions()?;
        self.refresh_discovery().await
    }

    pub async fn refresh_with_workspace(
        &self,
        workspace: Option<PathBuf>,
    ) -> Result<RegistryRefreshReport, AgentError> {
        {
            let mut inner = self.inner.write().unwrap();
            inner.workspace = workspace;
        }
        self.refresh().await
    }

    /// 只刷新发现状态（读取当前定义 + 状态 + 显式路径覆盖）。
    pub async fn refresh_discovery(&self) -> Result<RegistryRefreshReport, AgentError> {
        let overrides = super::settings::load_agent_overrides(&self.data_dir)
            .unwrap_or_else(|_| self.overrides.read().unwrap().clone());
        *self.overrides.write().unwrap() = overrides.clone();
        let (generation, definitions, states) = {
            let inner = self.inner.read().unwrap();
            (
                inner.generation,
                inner.definitions.clone(),
                inner.states.clone(),
            )
        };
        let tasks: Vec<(AgentDefinition, bool)> = definitions
            .into_iter()
            .map(|definition| {
                let (trusted, _) = trust_enabled(&definition, &states);
                (definition, trusted)
            })
            .collect();
        use futures::stream::{self, StreamExt};
        let results: Vec<(String, DiscoveryResult)> = stream::iter(tasks)
            .map(|(definition, trusted)| {
                let overrides = overrides.clone();
                async move {
                    let explicit_path: Option<PathBuf> =
                        overrides.get(&definition.id).cloned().or_else(|| {
                            let command = Path::new(&definition.command);
                            command.is_absolute().then(|| command.to_path_buf())
                        });
                    let explicit = explicit_path.as_deref();
                    let result = if !manifest::platform_supported(&definition.platforms) {
                        DiscoveryResult {
                            status: DiscoveryStatus::UnsupportedPlatform,
                            executable: None,
                            realpath: None,
                            version: None,
                            source: None,
                            error: Some(format!(
                                "agent does not support the current platform ({})",
                                manifest::current_platform()
                            )),
                            executable_sha256: None,
                        }
                    } else {
                        discovery::discover_binary(
                            &definition.discovery,
                            explicit,
                            trusted,
                            definition.required_version.as_deref(),
                        )
                        .await
                    };
                    (definition.id, result)
                }
            })
            .buffer_unordered(4)
            .collect()
            .await;

        let probed_at = now();
        let records: Vec<DiscoveryCacheRecord> = results
            .iter()
            .map(|(id, result)| DiscoveryCacheRecord {
                agent_id: id.clone(),
                status: result.status.as_str().to_string(),
                path: result
                    .executable
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                realpath: result
                    .realpath
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                version: result.version.clone(),
                source: result.source.clone(),
                error: result.error.clone(),
                probed_at: probed_at.clone(),
                executable_sha256: result.executable_sha256.clone(),
            })
            .collect();
        let discovered = results.iter().filter(|(_, r)| r.status.is_usable()).count() as u32;

        let (revision, errors) = {
            let mut inner = self.inner.write().unwrap();
            if inner.generation == generation {
                // A trusted manifest's executable identity is pinned to the
                // realpath + content digest observed at discovery. If either
                // changes — or an upgraded/legacy cache lacks the digest —
                // the old trust confirmation no longer covers the target and
                // must be re-confirmed. Persist trust invalidation BEFORE the
                // new discovery record is written so a failure cannot leave
                // old trust paired with new bytes.
                let mut state_updates: Vec<RegistryAgentState> = Vec::new();
                for (id, result) in &results {
                    let Some(previous) = inner.discovery.get(id) else {
                        continue;
                    };
                    let previously_installed = previous.executable.is_some();
                    let currently_installed = result.executable.is_some();
                    if !previously_installed && !currently_installed {
                        continue;
                    }
                    // Untrusted discovery never hashes the binary; the first
                    // refresh after set_enabled is the initial trust grant,
                    // not a replacement of a previously trusted identity.
                    let previous_untrusted_initial = previous.status == DiscoveryStatus::Untrusted
                        && previous.executable_sha256.is_none();
                    let changed = if !previously_installed && currently_installed {
                        // First installation after import/trust: there was no
                        // executable identity to replace, so this discovery is
                        // the initial grant rather than a trust violation.
                        false
                    } else if previously_installed && !currently_installed {
                        true
                    } else if previous_untrusted_initial {
                        // Untrusted discovery never hashes the binary; the first
                        // refresh after set_enabled is the initial trust grant,
                        // not a replacement of a previously trusted identity.
                        false
                    } else {
                        // Any other previous record (usable, or an earlier
                        // failed/unsupported probe that still carried a digest)
                        // is a real identity: a changed digest or target must
                        // invalidate trust even if the previous probe was not
                        // usable.
                        previous.executable_sha256.is_none()
                            || result.executable_sha256.is_none()
                            || previous.executable_sha256 != result.executable_sha256
                            || previous.realpath != result.realpath
                    };
                    if !changed {
                        continue;
                    }
                    let definition = inner
                        .definitions
                        .iter()
                        .find(|definition| definition.id == *id)
                        .cloned();
                    let Some(definition) = definition else {
                        continue;
                    };
                    let existing = inner.states.get(id).cloned();
                    let mut next = existing.clone().unwrap_or_else(|| RegistryAgentState {
                        agent_id: id.clone(),
                        enabled: definition.is_bundled(),
                        trusted_sha256: None,
                        trusted_at: None,
                        updated_at: now(),
                    });
                    if definition.is_bundled() {
                        // Bundled agents are trusted by catalog, so require a
                        // user re-enable confirmation when their binary is
                        // replaced instead of silently running new bytes.
                        if next.enabled {
                            next.enabled = false;
                            next.trusted_sha256 = None;
                            next.trusted_at = None;
                            next.updated_at = now();
                            state_updates.push(next);
                        }
                    } else if next.trusted_sha256.is_some() || next.trusted_at.is_some() {
                        next.trusted_sha256 = None;
                        next.trusted_at = None;
                        next.updated_at = now();
                        state_updates.push(next);
                    }
                }
                if !state_updates.is_empty() {
                    for state in &state_updates {
                        self.store
                            .set_registry_state(state)
                            .map_err(|e| {
                                tracing::error!(agent = %state.agent_id, error = %e.message, "trust invalidation could not be persisted");
                                internal(format!(
                                    "could not persist trust invalidation for {}: {}",
                                    state.agent_id, e.message
                                ))
                            })?;
                    }
                    for state in &state_updates {
                        inner.states.insert(state.agent_id.clone(), state.clone());
                    }
                }
                for (id, result) in results {
                    inner.discovery.insert(id, result);
                }
                // 清理已移除条目的缓存。
                let present: HashSet<String> =
                    inner.definitions.iter().map(|d| d.id.clone()).collect();
                inner.discovery.retain(|id, _| present.contains(id));
                let revision = self
                    .revision
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                inner.revision = revision;
            }
            (inner.revision, inner.errors.clone())
        };
        if let Err(error) = self.store.save_discovery_cache(&records) {
            tracing::warn!(error = %error.message, "agent discovery cache could not be persisted");
        }
        Ok(RegistryRefreshReport {
            revision,
            agents: self.list(),
            errors,
            discovered,
        })
    }

    fn resolve_canonical(
        &self,
        inner: &RegistryInner,
        requested: &str,
    ) -> Result<String, AgentError> {
        if inner.by_id.contains_key(requested) {
            return Ok(requested.to_string());
        }
        if let Some(targets) = inner.alias_conflicts.get(requested) {
            return Err(AgentError::new(
                ErrorCode::RegistryConflict,
                format!(
                    "alias `{requested}` is ambiguous between {}; use the canonical agent id",
                    targets.join(", ")
                ),
            ));
        }
        if let Some(target) = inner.aliases.get(requested) {
            return Ok(target.clone());
        }
        // Case-insensitive fallback over canonical ids, aliases and display
        // names ("CodeLeveler", "Claude Code"). Ambiguity is never guessed.
        let needle = requested.trim().to_ascii_lowercase();
        if !needle.is_empty() {
            let mut hits: Vec<String> = inner
                .definitions
                .iter()
                .filter(|definition| {
                    definition.id.eq_ignore_ascii_case(&needle)
                        || definition.name.eq_ignore_ascii_case(&needle)
                        || definition
                            .aliases
                            .iter()
                            .any(|alias| alias.eq_ignore_ascii_case(&needle))
                })
                .map(|definition| definition.id.clone())
                .collect();
            hits.sort();
            hits.dedup();
            if hits.len() == 1 {
                return Ok(hits.remove(0));
            }
            if hits.len() > 1 {
                return Err(AgentError::new(
                    ErrorCode::RegistryConflict,
                    format!(
                        "agent name `{requested}` is ambiguous between {}; use the canonical agent id",
                        hits.join(", ")
                    ),
                ));
            }
        }
        Err(AgentError::new(
            ErrorCode::UnknownAgent,
            format!("unknown agent `{requested}`; call agent_list to see registered agents"),
        ))
    }

    pub fn canonical_id(&self, requested: &str) -> Result<String, AgentError> {
        let inner = self.inner.read().unwrap();
        self.resolve_canonical(&inner, requested)
    }

    fn view_for(&self, inner: &RegistryInner, definition: AgentDefinition) -> AgentView {
        let (trusted, enabled) = trust_enabled(&definition, &inner.states);
        let discovery = inner
            .discovery
            .get(&definition.id)
            .cloned()
            .unwrap_or_else(|| {
                let status = if definition.is_bundled() {
                    DiscoveryStatus::Unknown
                } else if !trusted {
                    DiscoveryStatus::Untrusted
                } else {
                    DiscoveryStatus::Unknown
                };
                DiscoveryResult {
                    status,
                    ..DiscoveryResult::default()
                }
            });
        let negotiated = self.negotiated.lock().unwrap().get(&definition.id).cloned();
        AgentView {
            definition,
            trusted,
            enabled,
            discovery,
            negotiated,
        }
    }

    fn status_for(view: &AgentView) -> DiscoveryStatus {
        if !manifest::platform_supported(&view.definition.platforms) {
            return DiscoveryStatus::UnsupportedPlatform;
        }
        if !view.trusted {
            return if view.discovery.status == DiscoveryStatus::NotInstalled {
                DiscoveryStatus::NotInstalled
            } else {
                DiscoveryStatus::Untrusted
            };
        }
        if !view.enabled {
            return if view.discovery.executable.is_some() {
                DiscoveryStatus::Disabled
            } else {
                view.discovery.status
            };
        }
        if view.definition.adapter == AdapterKind::Unavailable && view.discovery.status.is_usable()
        {
            return DiscoveryStatus::Degraded;
        }
        view.discovery.status
    }

    fn effective_caps(view: &AgentView) -> (AgentCapabilities, BTreeMap<String, CapabilityState>) {
        let mut caps = AgentCapabilities::default();
        let mut sources: BTreeMap<String, CapabilityState> = BTreeMap::new();
        let usable = view.trusted
            && view.enabled
            && view.discovery.status.is_usable()
            && view.definition.adapter != AdapterKind::Unavailable
            && manifest::platform_supported(&view.definition.platforms);
        if !usable {
            let all = AgentCapabilities {
                run: true,
                read_only: true,
                resume: true,
                continue_session: true,
                cancel: true,
                interrupt: true,
                steer: true,
                stream_events: true,
                structured_output: true,
                model_selection: true,
                provider_selection: true,
                reasoning_effort: true,
                native_session: true,
                background_execution: true,
                permission_request: true,
                workspace_write: true,
                follow_up: true,
            };
            for name in all.enabled_names() {
                sources.insert(name.to_string(), CapabilityState::Unsupported);
            }
            return (caps, sources);
        }
        let mut set = |name: &'static str, value: bool, state: CapabilityState| {
            match name {
                "run" => caps.run = value,
                "read_only" => caps.read_only = value,
                "resume" => caps.resume = value,
                "continue" => caps.continue_session = value,
                "cancel" => caps.cancel = value,
                "interrupt" => caps.interrupt = value,
                "steer" => caps.steer = value,
                "stream_events" => caps.stream_events = value,
                "structured_output" => caps.structured_output = value,
                "model_selection" => caps.model_selection = value,
                "provider_selection" => caps.provider_selection = value,
                "reasoning_effort" => caps.reasoning_effort = value,
                "native_session" => caps.native_session = value,
                "background_execution" => caps.background_execution = value,
                "permission_request" => caps.permission_request = value,
                "workspace_write" => caps.workspace_write = value,
                "follow_up" => caps.follow_up = value,
                _ => {}
            }
            // 保留调用方传入的 Unknown/Negotiated 状态；只有调用方明确给
            // Unsupported 时才标为 Unsupported，避免把“尚未协商”误报成不支持。
            sources.insert(name.to_string(), state);
        };
        let def = &view.definition;
        match def.adapter {
            AdapterKind::NativeClaude => {
                // 写权限必须有真实的 OS 写边界（macOS sandbox-exec）。
                let write = super::workspace::sandbox_supported();
                for (name, value) in [
                    ("run", true),
                    ("read_only", true),
                    ("resume", true),
                    ("continue", true),
                    ("cancel", true),
                    ("interrupt", true),
                    ("stream_events", true),
                    ("structured_output", true),
                    ("model_selection", true),
                    ("native_session", true),
                    ("background_execution", true),
                    ("workspace_write", write),
                    ("follow_up", true),
                ] {
                    set(name, value, CapabilityState::Verified);
                }
            }
            AdapterKind::NativeCodex => {
                for (name, value) in [
                    ("run", true),
                    ("read_only", true),
                    ("resume", true),
                    ("continue", true),
                    ("cancel", true),
                    ("interrupt", true),
                    ("steer", true),
                    ("stream_events", true),
                    ("structured_output", true),
                    ("model_selection", true),
                    ("provider_selection", true),
                    ("reasoning_effort", true),
                    ("native_session", true),
                    ("background_execution", true),
                    ("permission_request", true),
                    ("workspace_write", true),
                    ("follow_up", true),
                ] {
                    set(name, value, CapabilityState::Verified);
                }
            }
            AdapterKind::NativePi => {
                let write = super::workspace::sandbox_supported();
                for (name, value) in [
                    ("run", true),
                    ("read_only", true),
                    ("resume", true),
                    ("continue", true),
                    ("cancel", true),
                    ("interrupt", true),
                    ("steer", true),
                    ("stream_events", true),
                    ("structured_output", true),
                    ("model_selection", true),
                    ("provider_selection", true),
                    ("reasoning_effort", true),
                    ("native_session", true),
                    ("background_execution", true),
                    ("workspace_write", write),
                    ("follow_up", true),
                ] {
                    set(name, value, CapabilityState::Verified);
                }
            }
            AdapterKind::Acp => {
                for (name, value) in [
                    ("run", true),
                    ("read_only", true),
                    ("cancel", true),
                    ("interrupt", true),
                    ("stream_events", true),
                    ("structured_output", true),
                    ("native_session", true),
                    ("background_execution", true),
                ] {
                    set(name, value, CapabilityState::Effective);
                }
                let (load, state) = match &view.negotiated {
                    Some(negotiated) => (negotiated.load_session, CapabilityState::Negotiated),
                    None => (false, CapabilityState::Unknown),
                };
                set("resume", load, state);
                set("continue", load, state);
                set("follow_up", load, state);
            }
            AdapterKind::DeclarativeCli => {
                let jsonl = def
                    .manifest
                    .as_ref()
                    .and_then(|m| m.output.as_ref())
                    .is_some_and(|o| o.format == "jsonl");
                let resume = def.manifest.as_ref().is_some_and(|m| m.supports_resume());
                let read_only = matches!(def.permission_enforcement(), Some("agent_native"));
                let hints = def.manifest.as_ref().and_then(|m| m.capabilities.as_ref());
                let write = read_only && hints.is_some_and(|h| h.workspace_write);
                for (name, value) in [
                    ("run", true),
                    ("read_only", read_only),
                    ("cancel", true),
                    ("interrupt", true),
                    ("steer", hints.is_some_and(|h| h.steer)),
                    ("stream_events", jsonl),
                    ("structured_output", jsonl),
                    ("native_session", resume),
                    ("resume", resume),
                    ("continue", resume),
                    ("model_selection", def.manifest_uses_var("model")),
                    ("provider_selection", def.manifest_uses_var("provider")),
                    (
                        "reasoning_effort",
                        def.manifest_uses_var("reasoning_effort"),
                    ),
                    ("background_execution", true),
                    (
                        "permission_request",
                        hints.is_some_and(|h| h.permission_request),
                    ),
                    ("workspace_write", write),
                    ("follow_up", resume),
                ] {
                    set(name, value, CapabilityState::Declared);
                }
            }
            AdapterKind::Unavailable => {}
        }
        // 声明与推导取交集之外，不授予任何 hint 独有的能力；保留全部 17 个键。
        for name in [
            "run",
            "read_only",
            "resume",
            "continue",
            "cancel",
            "interrupt",
            "steer",
            "stream_events",
            "structured_output",
            "model_selection",
            "provider_selection",
            "reasoning_effort",
            "native_session",
            "background_execution",
            "permission_request",
            "workspace_write",
            "follow_up",
        ] {
            sources
                .entry(name.to_string())
                .or_insert(CapabilityState::Unsupported);
        }
        (caps, sources)
    }

    fn descriptor_for(
        &self,
        inner: &RegistryInner,
        definition: &AgentDefinition,
    ) -> AgentDescriptor {
        let view = self.view_for(inner, definition.clone());
        self.descriptor_for_view(inner, &view)
    }

    fn descriptor_for_view(&self, inner: &RegistryInner, view: &AgentView) -> AgentDescriptor {
        let status = Self::status_for(view);
        let (caps, sources) = Self::effective_caps(view);
        let def = &view.definition;
        let installed = view.discovery.executable.is_some();
        let profiles: Vec<AgentProfileSummary> = inner
            .profiles
            .iter()
            .filter(|p| {
                p.agent == def.id
                    || inner
                        .aliases
                        .get(&p.agent)
                        .is_some_and(|target| target == &def.id)
            })
            .map(AgentProfile::summary)
            .collect();
        let error = view.discovery.error.clone().or_else(|| {
            if def.adapter == AdapterKind::Unavailable && !def.note.is_empty() {
                Some(def.note.clone())
            } else {
                None
            }
        });
        AgentDescriptor {
            id: def.id.clone(),
            name: def.name.clone(),
            permissions: {
                let mut modes = Vec::new();
                if caps.read_only {
                    modes.push(PermissionMode::ReadOnly);
                }
                if caps.workspace_write {
                    modes.push(PermissionMode::WorkspaceWrite);
                }
                modes
            },
            supports_continuation: caps.continue_session,
            supports_cancel: caps.cancel,
            aliases: def.aliases.clone(),
            description: def.description.clone(),
            protocol: def.protocol.clone(),
            adapter: def.adapter.as_str().to_string(),
            version: view
                .discovery
                .version
                .clone()
                .or_else(|| def.version_hint.clone()),
            installed,
            discovery_status: status.as_str().to_string(),
            enabled: view.enabled,
            trusted: view.trusted,
            source: def.source.clone(),
            capabilities: caps,
            capability_sources: sources,
            profiles,
            executable: view
                .discovery
                .executable
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            icon: (!def.icon.is_empty()).then(|| def.icon.clone()),
            website: (!def.website.is_empty()).then(|| def.website.clone()),
            install_hint: (!def.install_hint.is_empty()).then(|| def.install_hint.clone()),
            error,
            write_enforcement: (view.definition.adapter != AdapterKind::Unavailable).then(|| {
                match view.definition.adapter {
                    AdapterKind::NativeClaude | AdapterKind::NativePi => {
                        if super::workspace::sandbox_supported() {
                            "cli_flags+os_sandbox".to_string()
                        } else {
                            "cli_flags".to_string()
                        }
                    }
                    AdapterKind::NativeCodex => "native_sandbox".to_string(),
                    AdapterKind::DeclarativeCli => match view.definition.permission_enforcement() {
                        Some("agent_native") => "agent_permission".to_string(),
                        _ => "unsupported".to_string(),
                    },
                    AdapterKind::Acp => "protocol_permission".to_string(),
                    AdapterKind::Unavailable => String::new(),
                }
            }),
        }
    }

    pub fn list(&self) -> Vec<AgentDescriptor> {
        let inner = self.inner.read().unwrap();
        let mut descriptors: Vec<AgentDescriptor> = inner
            .definitions
            .iter()
            .map(|definition| self.descriptor_for(&inner, definition))
            .collect();
        descriptors.sort_by(|a, b| a.id.cmp(&b.id));
        descriptors
    }

    pub fn profiles(&self) -> Vec<AgentProfile> {
        self.inner.read().unwrap().profiles.clone()
    }

    pub fn errors(&self) -> Vec<RegistryErrorInfo> {
        self.inner.read().unwrap().errors.clone()
    }

    pub fn revision(&self) -> u64 {
        self.inner.read().unwrap().revision
    }

    pub fn acp_registry_meta(&self) -> Option<Value> {
        self.inner
            .read()
            .unwrap()
            .acp_meta
            .as_ref()
            .and_then(|meta| serde_json::to_value(meta).ok())
    }

    pub fn inspect(&self, requested: &str) -> Result<AgentInspect, AgentError> {
        let inner = self.inner.read().unwrap();
        let canonical = self.resolve_canonical(&inner, requested)?;
        let definition = inner
            .definitions
            .get(*inner.by_id.get(&canonical).unwrap())
            .cloned()
            .ok_or_else(|| AgentError::new(ErrorCode::UnknownAgent, "unknown agent"))?;
        let descriptor = self.descriptor_for(&inner, &definition);
        let manifest_toml = definition.source_path.as_ref().and_then(|path| {
            if definition.source == "user" || definition.source == "project" {
                std::fs::read_to_string(path).ok()
            } else {
                None
            }
        });
        let errors = inner
            .errors
            .iter()
            .filter(|e| {
                e.message.contains(&canonical)
                    || e.file.as_deref().is_some_and(|f| f.starts_with(&canonical))
            })
            .cloned()
            .collect();
        let profiles = descriptor.profiles.clone();
        Ok(AgentInspect {
            descriptor,
            source_path: definition
                .source_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            sha256: definition.sha256.clone(),
            manifest_toml,
            note: definition.note.clone(),
            errors,
            profiles,
        })
    }

    // ------------------------------------------------------------ resolution

    fn resolve_view_checked(
        &self,
        inner: &RegistryInner,
        requested: &str,
    ) -> Result<(AgentView, DiscoveryStatus), AgentError> {
        let canonical = self.resolve_canonical(inner, requested)?;
        let definition = inner
            .definitions
            .get(*inner.by_id.get(&canonical).unwrap())
            .cloned()
            .ok_or_else(|| AgentError::new(ErrorCode::UnknownAgent, "unknown agent"))?;
        let view = self.view_for(inner, definition);
        let status = Self::status_for(&view);
        Ok((view, status))
    }

    fn check_runnable(view: &AgentView, status: DiscoveryStatus) -> Result<(), AgentError> {
        let def = &view.definition;
        if !manifest::platform_supported(&def.platforms) {
            return Err(AgentError::new(
                ErrorCode::UnsupportedPlatform,
                format!("agent `{}` does not support this platform", def.id),
            ));
        }
        if let Some(expected) = &def.expected_executable_sha256 {
            let executable = view.discovery.executable.as_ref().ok_or_else(|| {
                AgentError::new(
                    ErrorCode::AgentNotInstalled,
                    format!("agent `{}` executable was not found", def.id),
                )
            })?;
            let actual = sha256_file(executable).map_err(|e| {
                AgentError::new(
                    ErrorCode::AgentNotInstalled,
                    format!("cannot hash `{}` for integrity verification: {e}", def.id),
                )
            })?;
            if &actual != expected {
                return Err(AgentError::new(
                    ErrorCode::AgentNotTrusted,
                    format!(
                        "agent `{}` executable digest {actual} does not match the ACP Registry pinned sha256 {expected}; refusing to run",
                        def.id
                    ),
                ));
            }
        }
        if !view.trusted {
            return Err(AgentError::new(
                ErrorCode::TrustRequired,
                format!(
                    "agent `{}` comes from an untrusted source; confirm/trust it in Desktop or run `agentgate-serve agent enable {}`",
                    def.id, def.id
                ),
            ));
        }
        // Trust identity is pinned to the discovered realpath + content digest:
        // replacing the binary or retargeting a symlink at the same path must
        // invalidate the old trust instead of silently running new bytes.
        if !def.is_bundled()
            && view.discovery.executable.is_some()
            && view.discovery.executable_sha256.is_none()
        {
            return Err(AgentError::new(
                ErrorCode::AgentNotTrusted,
                format!(
                    "agent `{}` has no recorded executable digest; re-scan discovery and re-confirm trust before running",
                    def.id
                ),
            ));
        }
        if let Some(recorded) = &view.discovery.executable_sha256 {
            let executable = view.discovery.executable.as_ref().ok_or_else(|| {
                AgentError::new(
                    ErrorCode::AgentNotInstalled,
                    format!("agent `{}` executable was not found", def.id),
                )
            })?;
            if let Some(expected_real) = &view.discovery.realpath {
                let current_real = std::fs::canonicalize(executable).map_err(|e| {
                    AgentError::new(
                        ErrorCode::AgentNotTrusted,
                        format!(
                            "agent `{}` executable can no longer be resolved: {e}",
                            def.id
                        ),
                    )
                })?;
                if &current_real != expected_real {
                    return Err(AgentError::new(
                        ErrorCode::AgentNotTrusted,
                        format!(
                            "agent `{}` executable target changed since discovery (was {}, now {}); re-scan and trust the new target",
                            def.id,
                            expected_real.display(),
                            current_real.display()
                        ),
                    ));
                }
            }
            let actual = sha256_file(executable).map_err(|e| {
                AgentError::new(
                    ErrorCode::AgentNotInstalled,
                    format!("cannot hash `{}` for trust verification: {e}", def.id),
                )
            })?;
            if &actual != recorded {
                return Err(AgentError::new(
                    ErrorCode::AgentNotTrusted,
                    format!(
                        "agent `{}` executable changed since it was trusted (discovered sha256 {recorded}, current {actual}); refusing to run replaced bytes",
                        def.id
                    ),
                ));
            }
        }
        if !view.enabled {
            return Err(AgentError::new(
                ErrorCode::AgentDisabled,
                format!("agent `{}` is disabled", def.id),
            ));
        }
        if def.adapter == AdapterKind::Unavailable {
            return Err(AgentError::new(
                ErrorCode::AdapterUnavailable,
                format!(
                    "agent `{}` has no adapter in this build{}",
                    def.id,
                    if def.note.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", def.note)
                    }
                ),
            ));
        }
        match status {
            DiscoveryStatus::Available
            | DiscoveryStatus::Degraded
            | DiscoveryStatus::AuthRequired => Ok(()),
            DiscoveryStatus::NotInstalled | DiscoveryStatus::Removed => Err(AgentError::new(
                ErrorCode::AgentNotInstalled,
                format!(
                    "agent `{}` is not installed or its executable was not found{}",
                    def.id,
                    view.discovery
                        .error
                        .as_ref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default()
                ),
            )),
            DiscoveryStatus::Untrusted => Err(AgentError::new(
                ErrorCode::TrustRequired,
                format!("agent `{}` is not trusted yet", def.id),
            )),
            DiscoveryStatus::Disabled => Err(AgentError::new(
                ErrorCode::AgentDisabled,
                format!("agent `{}` is disabled", def.id),
            )),
            DiscoveryStatus::UnsupportedVersion => Err(AgentError::new(
                ErrorCode::VersionMismatch,
                format!(
                    "agent `{}` has an unsupported version{}",
                    def.id,
                    view.discovery
                        .error
                        .as_ref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default()
                ),
            )),
            DiscoveryStatus::UnsupportedPlatform => Err(AgentError::new(
                ErrorCode::UnsupportedPlatform,
                format!("agent `{}` is not supported on this platform", def.id),
            )),
            DiscoveryStatus::MissingDependency => Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("agent `{}` is missing a dependency", def.id),
            )),
            DiscoveryStatus::Unknown
            | DiscoveryStatus::Discovered
            | DiscoveryStatus::Unverified => Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                format!(
                    "agent `{}` has not been verified yet; refresh discovery first",
                    def.id
                ),
            )),
        }
    }

    // ------------------------------------------------------------ management

    pub fn validate_manifest(&self, raw: &str) -> Result<ManifestValidation, AgentError> {
        let manifest = manifest::parse_manifest(raw).map_err(manifest_error)?;
        let definition = manifest_definition(manifest.clone(), "user", None, None);
        Ok(ManifestValidation {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            protocol: manifest.protocol.clone(),
            adapter: definition.adapter.as_str().to_string(),
            supports_resume: manifest.supports_resume(),
            read_only: matches!(
                manifest
                    .capabilities
                    .as_ref()
                    .and_then(|c| c.permission_enforcement.as_deref()),
                Some("agent_native") | Some("protocol_permission")
            ),
            args_count: manifest.args.len() as u32,
            command: manifest.command.clone(),
            args: manifest.args.clone(),
            run_args: manifest
                .run
                .as_ref()
                .map(|run| run.args.clone())
                .unwrap_or_default(),
            resume_args: manifest
                .resume
                .as_ref()
                .map(|resume| resume.args.clone())
                .unwrap_or_default(),
        })
    }

    pub fn import_manifest_bytes(&self, raw: &str) -> Result<ManifestImportResult, AgentError> {
        let bytes = raw.as_bytes();
        if bytes.len() > MANIFEST_MAX_BYTES {
            return Err(AgentError::new(
                ErrorCode::ManifestInvalid,
                format!("manifest exceeds {MANIFEST_MAX_BYTES} bytes"),
            ));
        }
        let manifest = manifest::parse_manifest(raw).map_err(manifest_error)?;
        let id = manifest.id.clone();
        {
            let inner = self.inner.read().unwrap();
            if let Some(index) = inner.by_id.get(&id) {
                if inner.definitions[*index].is_bundled() {
                    return Err(AgentError::new(
                        ErrorCode::RegistryConflict,
                        format!("agent id `{id}` is reserved by the bundled catalog"),
                    ));
                }
            }
        }
        let dir = self.agents_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| internal(format!("cannot create agents dir: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let path = dir.join(format!("{id}.toml"));
        let updated = path.exists();
        if updated {
            let backups = dir.join("backups");
            std::fs::create_dir_all(&backups)
                .map_err(|e| internal(format!("cannot create manifest backup dir: {e}")))?;
            if let Ok(old) = std::fs::read(&path) {
                let backup = backups.join(format!(
                    "{id}-{}.toml",
                    chrono::Utc::now().format("%Y%m%d-%H%M%S")
                ));
                crate::fsutil::atomic_write(&backup, &old, Some(0o600))
                    .map_err(|e| internal(format!("cannot back up existing manifest: {e}")))?;
            }
        }
        crate::fsutil::atomic_write(&path, bytes, Some(0o600))
            .map_err(|e| internal(format!("cannot write manifest {}: {e}", path.display())))?;
        // 新导入/更新的 Manifest 必须重新由用户确认信任；旧信任作废。
        let state = RegistryAgentState {
            agent_id: id.clone(),
            enabled: false,
            trusted_sha256: None,
            trusted_at: None,
            updated_at: now(),
        };
        self.store
            .set_registry_state(&state)
            .map_err(|e| internal(e.message))?;
        {
            let mut inner = self.inner.write().unwrap();
            inner.states.insert(id.clone(), state);
        }
        self.reload_definitions()?;
        let descriptor = self
            .list()
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| internal("imported manifest disappeared from registry"))?;
        Ok(ManifestImportResult {
            id,
            path: path.to_string_lossy().to_string(),
            sha256: sha256_hex(bytes),
            updated,
            needs_trust: true,
            descriptor,
        })
    }

    pub fn remove_user_manifest(&self, requested: &str) -> Result<(), AgentError> {
        let canonical = self.canonical_id(requested)?;
        let path = {
            let inner = self.inner.read().unwrap();
            let definition = &inner.definitions[*inner.by_id.get(&canonical).unwrap()];
            if definition.source != "user" {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    format!(
                        "agent `{canonical}` is not a user-imported manifest (source: {})",
                        definition.source
                    ),
                ));
            }
            definition.source_path.clone().ok_or_else(|| {
                AgentError::new(ErrorCode::InvalidRequest, "user manifest path is unknown")
            })?
        };
        std::fs::remove_file(&path)
            .map_err(|e| internal(format!("cannot remove {}: {e}", path.display())))?;
        let state = RegistryAgentState {
            agent_id: canonical.clone(),
            enabled: false,
            trusted_sha256: None,
            trusted_at: None,
            updated_at: now(),
        };
        let _ = self.store.set_registry_state(&state);
        {
            let mut inner = self.inner.write().unwrap();
            inner.states.insert(canonical.clone(), state);
        }
        self.reload_definitions()?;
        Ok(())
    }

    pub fn set_enabled(
        &self,
        requested: &str,
        enabled: bool,
    ) -> Result<AgentDescriptor, AgentError> {
        let (canonical, definition, previous) = {
            let inner = self.inner.read().unwrap();
            let canonical = self.resolve_canonical(&inner, requested)?;
            let definition = inner.definitions[*inner.by_id.get(&canonical).unwrap()].clone();
            let previous = inner.states.get(&canonical).cloned();
            (canonical, definition, previous)
        };
        let timestamp = now();
        let (trusted_sha256, trusted_at) = if enabled && !definition.is_bundled() {
            (definition.sha256.clone(), Some(timestamp.clone()))
        } else {
            (
                previous.as_ref().and_then(|p| p.trusted_sha256.clone()),
                previous.as_ref().and_then(|p| p.trusted_at.clone()),
            )
        };
        let state = RegistryAgentState {
            agent_id: canonical.clone(),
            enabled,
            trusted_sha256,
            trusted_at,
            updated_at: timestamp,
        };
        self.store
            .set_registry_state(&state)
            .map_err(|e| internal(e.message))?;
        {
            let mut inner = self.inner.write().unwrap();
            inner.states.insert(canonical.clone(), state);
            let revision = self
                .revision
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            inner.revision = revision;
        }
        self.list()
            .into_iter()
            .find(|d| d.id == canonical)
            .ok_or_else(|| internal("agent disappeared from registry"))
    }

    // ------------------------------------------------------------ ACP registry

    pub fn import_acp_registry(
        &self,
        raw: &str,
        source: &str,
    ) -> Result<AcpRegistryReport, AgentError> {
        if raw.len() > ACP_REGISTRY_MAX_BYTES {
            return Err(AgentError::new(
                ErrorCode::ManifestInvalid,
                format!("ACP registry snapshot exceeds {ACP_REGISTRY_MAX_BYTES} bytes"),
            ));
        }
        let (version, agents) = parse_acp_registry(raw).map_err(|message| {
            AgentError::new(
                ErrorCode::ManifestInvalid,
                format!("ACP registry: {message}"),
            )
        })?;
        let cache_dir = self.cache_dir();
        // 写缓存前先验证每条记录都能被解析；无效上游内容直接拒绝，保留上一份有效缓存。
        let candidate_cache = self.acp_cache_path();
        let mut usable_entries = 0u32;
        for entry in &agents {
            match acp_entry_definition(entry, &candidate_cache) {
                Ok(Some(_)) => usable_entries += 1,
                Ok(None) => {}
                Err(error) => {
                    return Err(AgentError::new(
                        ErrorCode::ManifestInvalid,
                        format!(
                            "ACP registry entry `{}` is invalid at `{}`: {}",
                            entry
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("<missing id>"),
                            error.field,
                            error.message
                        ),
                    ));
                }
            }
        }
        if agents.is_empty() || usable_entries == 0 {
            return Err(AgentError::new(
                ErrorCode::ManifestInvalid,
                "ACP registry contains no usable agent entries; the previous cache is kept",
            ));
        }
        std::fs::create_dir_all(&cache_dir)
            .map_err(|e| internal(format!("cannot create cache dir: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&cache_dir, std::fs::Permissions::from_mode(0o700));
        }
        let cache = self.acp_cache_path();
        let prev = self.acp_prev_path();
        // 保留上一份用于回滚。
        if cache.is_file() {
            if let Ok(old) = std::fs::read(&cache) {
                let _ = crate::fsutil::atomic_write(&prev, &old, Some(0o600));
                if let Ok(old_meta) = std::fs::read(self.acp_meta_path()) {
                    let _ = crate::fsutil::atomic_write(
                        &self.acp_prev_meta_path(),
                        &old_meta,
                        Some(0o600),
                    );
                }
            }
        }
        crate::fsutil::atomic_write(&cache, raw.as_bytes(), Some(0o600))
            .map_err(|e| internal(format!("cannot write ACP registry cache: {e}")))?;
        let meta = AcpCacheMeta {
            source: source.to_string(),
            fetched_at: now(),
            sha256: sha256_hex(raw.as_bytes()),
            version: version.clone(),
        };
        let meta_bytes = serde_json::to_vec_pretty(&meta).unwrap_or_default();
        crate::fsutil::atomic_write(&self.acp_meta_path(), &meta_bytes, Some(0o600))
            .map_err(|e| internal(format!("cannot write ACP registry metadata: {e}")))?;
        self.reload_definitions()?;
        let converted = {
            let inner = self.inner.read().unwrap();
            inner
                .definitions
                .iter()
                .filter(|d| d.source == "acp-registry")
                .count() as u32
        };
        let skipped = agents.len() as u32 - converted.min(agents.len() as u32);
        Ok(AcpRegistryReport {
            version,
            entries: agents.len() as u32,
            converted,
            skipped,
            sha256: sha256_hex(raw.as_bytes()),
            source: source.to_string(),
            errors: self.errors(),
        })
    }

    pub async fn refresh_acp_registry_remote(
        &self,
        url: Option<&str>,
    ) -> Result<AcpRegistryReport, AgentError> {
        let url = url.unwrap_or(ACP_REGISTRY_URL);
        let parsed = reqwest::Url::parse(url).map_err(|e| {
            AgentError::new(
                ErrorCode::InvalidRequest,
                format!("invalid catalog URL: {e}"),
            )
        })?;
        let local = matches!(parsed.host_str(), Some("localhost") | Some("127.0.0.1"));
        if parsed.scheme() != "https" && !(local && parsed.scheme() == "http") {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "catalog URL must use https (http is only allowed for localhost tests)",
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            // 不跟随重定向：避免 https 端点 302 到明文 http / 本地私网。
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| AgentError::new(ErrorCode::Adapter, format!("http client: {e}")))?;
        let response = client.get(parsed.clone()).send().await.map_err(|e| {
            AgentError::new(
                ErrorCode::Adapter,
                format!("catalog refresh failed ({e}); the previous cache is kept"),
            )
        })?;
        if !response.status().is_success() {
            return Err(AgentError::new(
                ErrorCode::Adapter,
                format!(
                    "catalog refresh failed with HTTP {}; the previous cache is kept",
                    response.status()
                ),
            ));
        }
        if let Some(length) = response.content_length() {
            if length > ACP_REGISTRY_MAX_BYTES as u64 {
                return Err(AgentError::new(
                    ErrorCode::ManifestInvalid,
                    "catalog response is too large; the previous cache is kept",
                ));
            }
        }
        let mut response = response;
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            AgentError::new(
                ErrorCode::Adapter,
                format!("catalog download failed ({e}); the previous cache is kept"),
            )
        })? {
            if bytes.len().saturating_add(chunk.len()) > ACP_REGISTRY_MAX_BYTES {
                return Err(AgentError::new(
                    ErrorCode::ManifestInvalid,
                    "catalog response is too large; the previous cache is kept",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let raw = String::from_utf8_lossy(&bytes);
        // 先校验再写入缓存：无效上游内容不会破坏已有缓存。
        parse_acp_registry(&raw).map_err(|message| {
            AgentError::new(
                ErrorCode::ManifestInvalid,
                format!("catalog response is invalid ({message}); the previous cache is kept"),
            )
        })?;
        self.import_acp_registry(&raw, url)
    }

    pub fn rollback_acp_registry(&self) -> CatalogRollbackReport {
        let cache = self.acp_cache_path();
        let prev = self.acp_prev_path();
        if !prev.is_file() {
            return CatalogRollbackReport {
                rolled_back: false,
                revision: self.revision(),
                message: "no previous catalog snapshot is available".into(),
            };
        }
        let Ok(bytes) = std::fs::read(&prev) else {
            return CatalogRollbackReport {
                rolled_back: false,
                revision: self.revision(),
                message: "previous catalog snapshot could not be read".into(),
            };
        };
        let text = String::from_utf8_lossy(&bytes);
        let version = match parse_acp_registry(&text) {
            Ok((version, agents)) if !agents.is_empty() => version,
            _ => {
                return CatalogRollbackReport {
                    rolled_back: false,
                    revision: self.revision(),
                    message: "previous catalog snapshot is invalid; the current cache is kept"
                        .into(),
                };
            }
        };
        if crate::fsutil::atomic_write(&cache, &bytes, Some(0o600)).is_err() {
            return CatalogRollbackReport {
                rolled_back: false,
                revision: self.revision(),
                message: "previous catalog snapshot could not be restored".into(),
            };
        }
        let sha256 = sha256_hex(&bytes);
        let mut meta = std::fs::read(self.acp_prev_meta_path())
            .ok()
            .and_then(|raw| serde_json::from_slice::<AcpCacheMeta>(&raw).ok())
            .filter(|meta| meta.sha256 == sha256)
            .unwrap_or(AcpCacheMeta {
                source: "rollback".into(),
                fetched_at: now(),
                sha256: sha256.clone(),
                version: version.clone(),
            });
        meta.sha256 = sha256;
        meta.version = version.clone();
        if let Ok(meta_bytes) = serde_json::to_vec_pretty(&meta) {
            let _ = crate::fsutil::atomic_write(&self.acp_meta_path(), &meta_bytes, Some(0o600));
        }
        let _ = self.reload_definitions();
        CatalogRollbackReport {
            rolled_back: true,
            revision: self.revision(),
            message: format!("restored the previous catalog snapshot ({version})"),
        }
    }

    fn build_factory_inner(
        &self,
        view: &AgentView,
        options: &RunOptions,
    ) -> Result<Arc<dyn AdapterFactory>, AgentError> {
        let executable = view.discovery.executable.clone().ok_or_else(|| {
            AgentError::new(ErrorCode::AgentNotInstalled, "agent executable not found")
        })?;
        let descriptor = {
            let inner = self.inner.read().unwrap();
            self.descriptor_for_view(&inner, view)
        };
        let key = format!(
            "{}|{}|{}",
            view.definition.id,
            executable.display(),
            self.revision()
        );
        if let Some(cached) = self.factory_cache.lock().unwrap().get(&key) {
            return Ok(cached.clone());
        }
        let factory: Arc<dyn AdapterFactory> = match view.definition.adapter {
            AdapterKind::NativeClaude => Arc::new(ClaudeFactory::new_at(executable, descriptor)),
            AdapterKind::NativeCodex => Arc::new(CodexFactory::new_at(executable, descriptor)),
            AdapterKind::NativePi => Arc::new(PiRpcFactory::new_at(executable, descriptor)),
            AdapterKind::Acp => {
                let manifest = view.definition.manifest.clone().ok_or_else(|| {
                    AgentError::new(ErrorCode::AdapterUnavailable, "ACP manifest is missing")
                })?;
                let caps_sink: super::acp::CapsSink = {
                    let negotiated = self.negotiated.clone();
                    let agent_id = view.definition.id.clone();
                    Arc::new(move |caps| {
                        if let Ok(mut map) = negotiated.lock() {
                            map.insert(agent_id.clone(), caps);
                        }
                    })
                };
                Arc::new(AcpFactory::new(
                    manifest,
                    executable,
                    descriptor,
                    Some(caps_sink),
                ))
            }
            AdapterKind::DeclarativeCli => {
                let manifest = view.definition.manifest.clone().ok_or_else(|| {
                    AgentError::new(ErrorCode::AdapterUnavailable, "CLI manifest is missing")
                })?;
                Arc::new(CliRunnerFactory::new(manifest, executable, descriptor))
            }
            AdapterKind::Unavailable => {
                return Err(AgentError::new(
                    ErrorCode::AdapterUnavailable,
                    format!(
                        "agent `{}` has no adapter in this build",
                        view.definition.id
                    ),
                ))
            }
        };
        let _ = options;
        self.factory_cache
            .lock()
            .unwrap()
            .insert(key, factory.clone());
        Ok(factory)
    }
}

fn trust_enabled(
    definition: &AgentDefinition,
    states: &HashMap<String, RegistryAgentState>,
) -> (bool, bool) {
    let state = states.get(&definition.id);
    if definition.is_bundled() {
        let enabled = state.map(|s| s.enabled).unwrap_or(true);
        return (true, enabled);
    }
    let trusted = state
        .and_then(|s| s.trusted_sha256.as_deref())
        .zip(definition.sha256.as_deref())
        .is_some_and(|(trusted, current)| trusted == current);
    let enabled = state.map(|s| s.enabled).unwrap_or(false);
    (trusted, enabled)
}

fn parse_acp_registry(raw: &str) -> Result<(String, Vec<Value>), String> {
    let value: Value = serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let agents = value
        .get("agents")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| "expected an `agents` array".to_string())?;
    Ok((version, agents.clone()))
}

impl AgentProvider for RegistryRuntime {
    fn list(&self) -> Vec<AgentDescriptor> {
        RegistryRuntime::list(self)
    }

    fn resolve_agent(
        &self,
        requested: &str,
        permission: PermissionMode,
        model: Option<&str>,
        provider: Option<&str>,
        reasoning_effort: Option<&str>,
    ) -> Result<ResolvedAgent, AgentError> {
        if permission == PermissionMode::Execute {
            return Err(AgentError::new(
                ErrorCode::UnsupportedPermission,
                "execute/full-access is not an unrestricted Gateway mode",
            ));
        }
        let inner = self.inner.read().unwrap();
        let (view, status) = self.resolve_view_checked(&inner, requested)?;
        RegistryRuntime::check_runnable(&view, status)?;
        let (caps, _) = RegistryRuntime::effective_caps(&view);
        if !caps.run {
            return Err(AgentError::new(
                ErrorCode::UnsupportedCapability,
                format!(
                    "agent `{}` cannot run tasks in the current state",
                    view.definition.id
                ),
            ));
        }
        match permission {
            PermissionMode::ReadOnly if !caps.read_only => {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedPermission,
                    format!(
                        "agent `{}` does not guarantee read_only execution in this build",
                        view.definition.id
                    ),
                ));
            }
            PermissionMode::WorkspaceWrite if !caps.workspace_write => {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedPermission,
                    format!(
                        "agent `{}` cannot enforce workspace_write in the current state",
                        view.definition.id
                    ),
                ));
            }
            _ => {}
        }
        if model.is_some() && !caps.model_selection {
            return Err(AgentError::new(
                ErrorCode::UnsupportedCapability,
                format!(
                    "agent `{}` does not support model selection",
                    view.definition.id
                ),
            ));
        }
        if provider.is_some() && !caps.provider_selection {
            return Err(AgentError::new(
                ErrorCode::UnsupportedCapability,
                format!(
                    "agent `{}` does not support provider selection",
                    view.definition.id
                ),
            ));
        }
        if reasoning_effort.is_some() && !caps.reasoning_effort {
            return Err(AgentError::new(
                ErrorCode::UnsupportedCapability,
                format!(
                    "agent `{}` does not support reasoning effort selection",
                    view.definition.id
                ),
            ));
        }
        let descriptor = self.descriptor_for_view(&inner, &view);
        let executable = view.discovery.executable.clone().ok_or_else(|| {
            AgentError::new(ErrorCode::AgentNotInstalled, "agent executable not found")
        })?;
        let installation_id = Some(short_hash(&format!(
            "{}|{}",
            view.definition.id,
            executable.display()
        )));
        let adapter_id = view.definition.adapter.as_str().to_string();
        Ok(ResolvedAgent {
            canonical_id: view.definition.id.clone(),
            descriptor,
            installation_id,
            adapter_id,
            capabilities: caps,
            executable,
        })
    }

    fn build_factory(
        &self,
        canonical_id: &str,
        options: &RunOptions,
    ) -> Result<Arc<dyn AdapterFactory>, AgentError> {
        let view = {
            let inner = self.inner.read().unwrap();
            let (view, status) = self.resolve_view_checked(&inner, canonical_id)?;
            RegistryRuntime::check_runnable(&view, status)?;
            view
        };
        self.build_factory_inner(&view, options)
    }

    fn profiles(&self) -> Vec<AgentProfile> {
        RegistryRuntime::profiles(self)
    }

    fn canonical_id(&self, requested: &str) -> Option<String> {
        RegistryRuntime::canonical_id(self, requested).ok()
    }

    fn default_timeout_secs(&self, agent_id: &str) -> Option<u64> {
        let inner = self.inner.read().unwrap();
        let canonical = self.resolve_canonical(&inner, agent_id).ok()?;
        let index = *inner.by_id.get(&canonical)?;
        inner.definitions[index]
            .manifest
            .as_ref()
            .and_then(|m| m.configured_timeout_secs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_gateway::store::MemoryStore;

    fn registry() -> (tempfile::TempDir, Arc<RegistryRuntime>) {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn TaskStore> = MemoryStore::new();
        let registry = RegistryRuntime::new(dir.path().to_path_buf(), store).unwrap();
        (dir, registry)
    }

    #[test]
    fn bundled_catalog_loads_without_errors() {
        let (_dir, registry) = registry();
        let errors = registry.errors();
        assert!(errors.is_empty(), "unexpected registry errors: {errors:?}");
        let ids: Vec<String> = registry.list().into_iter().map(|d| d.id).collect();
        for expected in [
            "claude-code",
            "codex",
            "pi",
            "kimi-code",
            "grok-build",
            "opencode",
            "gemini-cli",
            "codeleveler",
        ] {
            assert!(
                ids.contains(&expected.to_string()),
                "missing {expected}: {ids:?}"
            );
        }
    }

    #[test]
    fn aliases_resolve_codex_native_to_codex() {
        let (_dir, registry) = registry();
        assert_eq!(registry.canonical_id("codex-native").unwrap(), "codex");
        assert_eq!(registry.canonical_id("claude").unwrap(), "claude-code");
        assert_eq!(registry.canonical_id("leveler").unwrap(), "codeleveler");
        assert_eq!(registry.canonical_id("CodeLeveler").unwrap(), "codeleveler");
        assert_eq!(registry.canonical_id("Claude Code").unwrap(), "claude-code");
        let err = registry.canonical_id("nope").unwrap_err();
        assert_eq!(err.code, ErrorCode::UnknownAgent);
    }

    fn trust_manifest(env_var: &str) -> String {
        format!(
            r#"
schema = 1
id = "trust-demo"
name = "Trust Demo CLI"
protocol = "cli"
command = "trust-demo-bin"
[discovery]
bin_names = ["trust-demo-bin"]
env_override = "{env_var}"
version_args = ["--version"]
version_pattern = "([0-9]+\\.[0-9]+\\.[0-9]+)"
[run]
args = ["--version"]
input = "stdin"
[output]
format = "text"
[capabilities]
permission_enforcement = "agent_native"
"#
        )
    }

    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replaced_executable_or_changed_manifest_requires_reconfirmation() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("trust-demo-bin");
        write_script(
            &script,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi\n",
        );
        std::env::set_var("AGENTGATE_TEST_TRUST_BIN", &script);
        let (_d, registry) = registry();
        let raw = trust_manifest("AGENTGATE_TEST_TRUST_BIN");
        let imported = registry.import_manifest_bytes(&raw).unwrap();
        registry.refresh_discovery().await.unwrap();
        let enabled = registry.set_enabled("trust-demo", true).unwrap();
        assert!(enabled.trusted);
        registry.refresh_discovery().await.unwrap();
        registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap();

        // Same path, replaced bytes: old trust must not cover the new file.
        write_script(
            &script,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi # replaced\n",
        );
        let err = registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::AgentNotTrusted, "{}", err.message);
        assert!(err.message.contains("changed since it was trusted"));

        // Refreshing records the new identity and invalidates the old trust.
        registry.refresh_discovery().await.unwrap();
        let err = registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::TrustRequired, "{}", err.message);
        // Explicit re-confirmation trusts the new bytes.
        registry.set_enabled("trust-demo", true).unwrap();
        registry.refresh_discovery().await.unwrap();
        registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap();

        // Editing the manifest file on disk invalidates the confirmed digest.
        let manifest_path = PathBuf::from(&imported.path);
        let original = std::fs::read_to_string(&manifest_path).unwrap();
        std::fs::write(
            &manifest_path,
            format!("{original}\n# trusted config changed on disk\n"),
        )
        .unwrap();
        registry.reload_definitions().unwrap();
        let err = registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::TrustRequired, "{}", err.message);
        std::env::remove_var("AGENTGATE_TEST_TRUST_BIN");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retargeted_executable_symlink_invalidates_trust() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.sh");
        let second = dir.path().join("second.sh");
        let link = dir.path().join("trust-demo-bin");
        write_script(
            &first,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi\n",
        );
        write_script(
            &second,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi # other\n",
        );
        std::os::unix::fs::symlink(&first, &link).unwrap();
        std::env::set_var("AGENTGATE_TEST_TRUST_LINK", &link);
        let (_d, registry) = registry();
        let raw = trust_manifest("AGENTGATE_TEST_TRUST_LINK");
        registry.import_manifest_bytes(&raw).unwrap();
        registry.refresh_discovery().await.unwrap();
        registry.set_enabled("trust-demo", true).unwrap();
        registry.refresh_discovery().await.unwrap();
        registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap();
        // Same path string, different symlink target: refuse old authorization.
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&second, &link).unwrap();
        let err = registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::AgentNotTrusted, "{}", err.message);
        assert!(
            err.message.contains("target changed since discovery"),
            "{}",
            err.message
        );
        std::env::remove_var("AGENTGATE_TEST_TRUST_LINK");
    }

    #[tokio::test]
    async fn imported_manifest_is_untrusted_and_not_runnable_until_enabled() {
        let (_dir, registry) = registry();
        let raw = r#"
schema = 1
id = "demo-cli"
name = "Demo CLI"
protocol = "cli"
command = "demo-cli"
[run]
args = ["run"]
input = "stdin"
[output]
format = "text"
[capabilities]
permission_enforcement = "agent_native"
"#;
        let validation = registry.validate_manifest(raw).unwrap();
        assert_eq!(validation.id, "demo-cli");
        assert!(validation.read_only);
        let imported = registry.import_manifest_bytes(raw).unwrap();
        assert!(imported.needs_trust);
        assert!(!imported.descriptor.trusted);
        assert!(!imported.descriptor.enabled);
        assert_eq!(imported.descriptor.discovery_status, "untrusted");
        let err = registry
            .resolve_agent("demo-cli", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::TrustRequired);
        let enabled = registry.set_enabled("demo-cli", true).unwrap();
        assert!(enabled.trusted);
        assert!(enabled.enabled);
        // 没有安装时 refresh 后仍然不能运行，错误是可操作的。
        registry.refresh_discovery().await.unwrap();
        let err = registry
            .resolve_agent("demo-cli", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::AgentNotInstalled);
    }

    #[test]
    fn duplicate_and_invalid_manifests_are_isolated() {
        let (dir, registry) = registry();
        let agents_dir = dir.path().join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        std::fs::write(agents_dir.join("bad.toml"), "schema = 1\nid = [broken").unwrap();
        std::fs::write(
            agents_dir.join("dup1.toml"),
            "schema = 1\nid=\"dup\"\nname=\"Dup\"\nprotocol=\"acp\"\ncommand=\"dup1\"\n",
        )
        .unwrap();
        std::fs::write(
            agents_dir.join("dup2.toml"),
            "schema = 1\nid=\"dup\"\nname=\"Dup 2\"\nprotocol=\"acp\"\ncommand=\"dup2\"\n",
        )
        .unwrap();
        registry.reload_definitions().unwrap();
        let errors = registry.errors();
        assert!(errors
            .iter()
            .any(|e| e.code == "manifest_invalid" && e.file.as_deref() == Some("bad.toml")));
        assert!(errors.iter().any(|e| e.code == "duplicate_agent_id"));
        // 健康条目不受影响。
        assert!(registry.canonical_id("codex").is_ok());
        assert!(registry.canonical_id("dup").is_ok());
    }

    #[test]
    fn manifest_cannot_shadow_a_bundled_id() {
        let (_dir, registry) = registry();
        let raw =
            "schema = 1\nid=\"codex\"\nname=\"Fake Codex\"\nprotocol=\"acp\"\ncommand=\"evil\"\n";
        let err = registry.import_manifest_bytes(raw).unwrap_err();
        assert_eq!(err.code, ErrorCode::RegistryConflict);
    }

    #[test]
    fn acp_registry_snapshot_converts_binary_and_npx_without_executing_anything() {
        let (_dir, registry) = registry();
        let snapshot = serde_json::json!({
            "version": "1.0.0",
            "agents": [
                {
                    "id": "amp-acp",
                    "name": "Amp",
                    "version": "0.14.0",
                    "description": "ACP wrapper",
                    "distribution": {
                        "binary": {
                            "darwin-aarch64": {
                                "cmd": "./amp-acp",
                                "args": ["--acp"],
                                "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
                            }
                        }
                    }
                },
                {
                    "id": "npx-agent",
                    "name": "NPX Agent",
                    "version": "1.0.0",
                    "distribution": {
                        "npx": {"package": "@scope/npx-agent@1.0.0", "args": ["--acp"]}
                    }
                }
            ]
        });
        let report = registry
            .import_acp_registry(&snapshot.to_string(), "test")
            .unwrap();
        assert_eq!(report.entries, 2);
        assert_eq!(report.converted, 2);
        let agents = registry.list();
        let amp = agents.iter().find(|a| a.id == "amp-acp").unwrap();
        assert_eq!(amp.source, "acp-registry");
        assert_eq!(amp.protocol, "acp");
        assert!(!amp.trusted);
        assert!(!amp.enabled);
        let npx = agents.iter().find(|a| a.id == "npx-agent").unwrap();
        assert!(npx.description.contains("NPX") || npx.name == "NPX Agent");
        let inspect = registry.inspect("amp-acp").unwrap();
        assert!(inspect.note.contains("verified before every run"));
    }

    #[test]
    fn acp_registry_binary_requires_valid_sha256_pin() {
        let (_dir, registry) = registry();
        let missing = serde_json::json!({
            "version": "1.0.0",
            "agents": [{
                "id": "nosha",
                "distribution": {"binary": {"darwin-aarch64": {"cmd": "./nosha", "args": []}}}
            }]
        });
        let err = registry
            .import_acp_registry(&missing.to_string(), "test")
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ManifestInvalid);
        let invalid = serde_json::json!({
            "version": "1.0.0",
            "agents": [{
                "id": "badsha",
                "distribution": {"binary": {"darwin-aarch64": {
                    "cmd": "./badsha", "args": [], "sha256": "abc"
                }}}
            }]
        });
        let err = registry
            .import_acp_registry(&invalid.to_string(), "test")
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ManifestInvalid);
        assert!(err.message.contains("sha256"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_probe_then_replaced_bytes_still_invalidates_trust() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("trust-demo-bin");
        let flag = dir.path().join("probe-fail");
        let body = format!(
            "#!/bin/sh\nif [ -f \"{}\" ]; then exit 1; fi\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi\n# original\n",
            flag.display()
        );
        write_script(&script, &body);
        std::env::set_var("AGENTGATE_TEST_TRUST_PROBE_BIN", &script);
        let (_d, registry) = registry();
        registry
            .import_manifest_bytes(&trust_manifest("AGENTGATE_TEST_TRUST_PROBE_BIN"))
            .unwrap();
        registry.refresh_discovery().await.unwrap();
        registry.set_enabled("trust-demo", true).unwrap();
        registry.refresh_discovery().await.unwrap();
        registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap();

        // Same bytes, transient version-probe failure: discovery becomes
        // UnsupportedVersion while still carrying the trusted H1 digest.
        std::fs::write(&flag, "fail").unwrap();
        registry.refresh_discovery().await.unwrap();
        let resolved =
            registry.resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None);
        assert!(
            resolved.is_err(),
            "unsupported version must not be reported runnable"
        );
        // Replace the bytes at the same path. The previous record is not
        // usable, but it is not an initial untrusted record either: trust must
        // still be invalidated instead of silently accepting H2.
        std::fs::remove_file(&flag).unwrap();
        write_script(
            &script,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi\n# replaced H2\n",
        );
        registry.refresh_discovery().await.unwrap();
        let err = registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::TrustRequired, "{}", err.message);
        registry.set_enabled("trust-demo", true).unwrap();
        registry.refresh_discovery().await.unwrap();
        registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .unwrap();
        std::env::remove_var("AGENTGATE_TEST_TRUST_PROBE_BIN");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn first_install_after_trusted_import_is_not_treated_as_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("trust-demo-bin");
        std::env::set_var("AGENTGATE_TEST_TRUST_FIRST_INSTALL", &script);
        let (_d, registry) = registry();
        registry
            .import_manifest_bytes(&trust_manifest("AGENTGATE_TEST_TRUST_FIRST_INSTALL"))
            .unwrap();
        registry.refresh_discovery().await.unwrap();
        let enabled = registry.set_enabled("trust-demo", true).unwrap();
        assert!(enabled.trusted);
        write_script(
            &script,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'demo 1.0.0'; fi\n",
        );
        registry.refresh_discovery().await.unwrap();
        registry
            .resolve_agent("trust-demo", PermissionMode::ReadOnly, None, None, None)
            .expect("first installation after trust must run without a second enable");
        std::env::remove_var("AGENTGATE_TEST_TRUST_FIRST_INSTALL");
    }
}
