//! 客户端注册表:MuxLayer 认识哪些客户端、怎么接、配置在哪、装没装。
//!
//! 这是唯一来源 —— 界面、状态判断、变更、连接测试都从这里取,不再各自硬编码。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::errors::{codes, AppError};
use crate::storage::apply_history::ClientSnapshot;
use crate::tools::client_connection::{ConfigReadFailure, ConnectionOnDisk, GatewayTarget};
use crate::tools::config_plan::ChangePlan;
use crate::tools::{
    atomcode, claude_code, claude_desktop, codeleveler, codex, deepseek_harness, gemini_cli,
    grok_build, kimi_cli, opencode,
};

/// 接入 Claude Code 时写入的默认模型名(网关再映射到实际供应商模型)。
/// 必须是 Claude Code 认识的名字,否则它每次启动都警告并猜一个上下文窗口。
pub const CLAUDE_CODE_MODEL: &str = "claude-sonnet-5-5";

/// 客户端 id。序列化后的字符串也是 `client_apply_history.client_id` 的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ClientId {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "atomcode")]
    AtomCode,
    Gemini,
    KimiCli,
    GrokBuild,
    DeepseekHarness,
    #[serde(rename = "codeleveler")]
    CodeLeveler,
}

pub const ALL: [ClientId; 10] = [
    ClientId::ClaudeCode,
    ClientId::ClaudeDesktop,
    ClientId::Codex,
    ClientId::OpenCode,
    ClientId::AtomCode,
    ClientId::Gemini,
    ClientId::KimiCli,
    ClientId::GrokBuild,
    ClientId::DeepseekHarness,
    ClientId::CodeLeveler,
];

/// 客户端和网关之间说的协议。取值与路由档案的 input_protocol 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ClientProtocol {
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    #[serde(rename = "openai_chat_completions")]
    OpenAiChatCompletions,
    AnthropicMessages,
    Gemini,
}

/// 现在能不能接入;不能时说明缺什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ConnectSupport {
    Supported,
    /// Claude Desktop 还没启用过第三方推理网关,没有可写的配置目录。
    RequiresThirdPartyMode,
    UnsupportedPlatform,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    /// 找到了可执行文件或应用。
    Installed,
    /// 没找到程序,但有它的配置文件(可能装在我们没查的位置)。
    ConfigOnly,
    NotInstalled,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientInstall {
    pub state: InstallState,
    pub program_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientConfigFile {
    pub name: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientRegistryEntry {
    pub id: ClientId,
    pub display_name: String,
    pub description: String,
    pub icon: String,
    pub protocol: ClientProtocol,
    pub connect_support: ConnectSupport,
    pub config_files: Vec<ClientConfigFile>,
    pub install: ClientInstall,
    pub supports_mcp: bool,
}

/// request_logs.client 里哪些值属于这个客户端。网关按 User-Agent 归类,认不出的
/// User-Agent 会原样记第一段,所以除了归类名还要认原始前缀。
pub struct LogIdentity {
    pub names: &'static [&'static str],
    pub prefixes: &'static [&'static str],
}

impl ClientId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::ClaudeDesktop => "claude_desktop",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::AtomCode => "atomcode",
            Self::Gemini => "gemini",
            Self::KimiCli => "kimi_cli",
            Self::GrokBuild => "grok_build",
            Self::DeepseekHarness => "deepseek_harness",
            Self::CodeLeveler => "codeleveler",
        }
    }

    /// 旧命令用过的几种写法也认。
    pub fn parse(id: &str) -> Result<Self, AppError> {
        let canonical = match id {
            "claude-code" => "claude_code",
            "gemini_cli" => "gemini",
            "kimi" => "kimi_cli",
            "grok" => "grok_build",
            "dsh" => "deepseek_harness",
            "leveler" => "codeleveler",
            other => other,
        };
        ALL.into_iter()
            .find(|client| client.as_str() == canonical)
            .ok_or_else(|| AppError::validation("unknown client_id"))
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::AtomCode => "AtomCode",
            Self::Gemini => "Gemini CLI",
            Self::KimiCli => "Kimi CLI",
            Self::GrokBuild => "Grok Build",
            Self::DeepseekHarness => "DeepSeek Harness",
            Self::CodeLeveler => "CodeLeveler",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ClaudeCode => {
                "Anthropic's CLI for Claude. Agentic coding tool with terminal integration."
            }
            Self::ClaudeDesktop => {
                "Anthropic's desktop app. Uses a third-party inference gateway profile."
            }
            Self::Codex => {
                "OpenAI's CLI coding agent. Supports OpenAI Responses API and chat completions."
            }
            Self::OpenCode => {
                "Open-source terminal AI coding assistant. Supports multiple providers."
            }
            Self::AtomCode => {
                "Open-source AI coding agent in your terminal. Uses OpenAI-compatible API."
            }
            Self::Gemini => {
                "Google's AI coding CLI. Uses Gemini API with OpenAI-compatible endpoint support."
            }
            Self::KimiCli => "Moonshot Kimi Code CLI. OpenAI-compatible providers in config.toml.",
            Self::GrokBuild => "xAI Grok Build CLI. Custom models in ~/.grok/config.toml.",
            Self::DeepseekHarness => {
                "DeepSeek Harness (dsh). Custom OpenAI-compatible provider in settings.yaml."
            }
            Self::CodeLeveler => "CodeLeveler CLI. OpenAI Chat provider in ~/.leveler/config.toml.",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::ClaudeCode => "terminal",
            Self::Codex => "code",
            Self::OpenCode => "braces",
            Self::AtomCode => "atom",
            _ => "sparkles",
        }
    }

    pub fn protocol(self) -> ClientProtocol {
        match self {
            Self::ClaudeCode | Self::ClaudeDesktop => ClientProtocol::AnthropicMessages,
            Self::Codex | Self::GrokBuild | Self::OpenCode => ClientProtocol::OpenAiResponses,
            Self::Gemini => ClientProtocol::Gemini,
            Self::AtomCode | Self::KimiCli | Self::DeepseekHarness | Self::CodeLeveler => {
                ClientProtocol::OpenAiChatCompletions
            }
        }
    }

    /// CLI 可执行文件名(精确 basename,见 process_detect 的匹配规则)。桌面 App 不在
    /// 这里 —— 它们不读这些 CLI 配置,也不该出现在「结束进程」列表里。
    pub fn process_names(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &["claude"],
            Self::ClaudeDesktop => &[],
            Self::Codex => &["codex"],
            Self::OpenCode => &["opencode"],
            Self::AtomCode => &["atomcode"],
            Self::Gemini => &["gemini"],
            Self::KimiCli => &["kimi"],
            Self::GrokBuild => &["grok"],
            Self::DeepseekHarness => &["dsh"],
            Self::CodeLeveler => &["leveler"],
        }
    }

    /// 官方安装脚本使用的、不在常见 bin 目录里的位置(相对家目录)。
    fn extra_bin_dirs(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &[".claude/local"],
            Self::OpenCode => &[".opencode/bin"],
            Self::GrokBuild => &[".grok/bin"],
            Self::AtomCode => &[".atomcode/bin"],
            Self::CodeLeveler => &[".leveler/bin"],
            _ => &[],
        }
    }

    pub fn supports_mcp(self) -> bool {
        matches!(
            self,
            Self::ClaudeCode | Self::Codex | Self::Gemini | Self::OpenCode
        )
    }

    /// `None`:网关无法从请求里认出这个客户端。
    pub fn log_identity(self) -> Option<LogIdentity> {
        let (names, prefixes): (&'static [_], &'static [_]) = match self {
            Self::ClaudeCode => (&["Claude Code"], &[]),
            Self::Codex => (&["Codex"], &["codex_"]),
            Self::OpenCode => (&["OpenCode"], &[]),
            Self::AtomCode => (&["AtomCode"], &[]),
            Self::Gemini => (&["Gemini CLI"], &["GeminiCLI"]),
            Self::KimiCli => (&["Kimi CLI"], &[]),
            Self::GrokBuild => (&["Grok Build"], &[]),
            Self::DeepseekHarness => (&["DeepSeek Harness"], &[]),
            Self::ClaudeDesktop | Self::CodeLeveler => return None,
        };
        Some(LogIdentity { names, prefixes })
    }

    pub fn token_error_code(self) -> &'static str {
        match self {
            Self::ClaudeCode => codes::CLAUDE_TOKEN_UNAVAILABLE,
            Self::ClaudeDesktop => codes::CLAUDE_DESKTOP_TOKEN_UNAVAILABLE,
            Self::Codex => codes::CODEX_TOKEN_UNAVAILABLE,
            Self::OpenCode => codes::OPENCODE_TOKEN_UNAVAILABLE,
            Self::AtomCode => codes::ATOMCODE_TOKEN_UNAVAILABLE,
            Self::Gemini => codes::GEMINI_TOKEN_UNAVAILABLE,
            Self::KimiCli => codes::KIMI_TOKEN_UNAVAILABLE,
            Self::GrokBuild => codes::GROK_TOKEN_UNAVAILABLE,
            Self::DeepseekHarness => codes::DSH_TOKEN_UNAVAILABLE,
            Self::CodeLeveler => codes::LEVELER_TOKEN_UNAVAILABLE,
        }
    }

    pub fn write_error_code(self) -> &'static str {
        match self {
            Self::ClaudeCode => codes::CLAUDE_CONFIG_WRITE_FAILED,
            Self::ClaudeDesktop => codes::CLAUDE_DESKTOP_WRITE_FAILED,
            Self::Codex => codes::CODEX_CONFIG_WRITE_FAILED,
            Self::OpenCode => codes::OPENCODE_CONFIG_WRITE_FAILED,
            Self::AtomCode => codes::ATOMCODE_CONFIG_WRITE_FAILED,
            Self::Gemini => codes::GEMINI_CONFIG_WRITE_FAILED,
            Self::KimiCli => codes::KIMI_CONFIG_WRITE_FAILED,
            Self::GrokBuild => codes::GROK_CONFIG_WRITE_FAILED,
            Self::DeepseekHarness => codes::DSH_CONFIG_WRITE_FAILED,
            Self::CodeLeveler => codes::LEVELER_CONFIG_WRITE_FAILED,
        }
    }

    pub fn restore_error_code(self) -> &'static str {
        match self {
            Self::ClaudeCode => codes::CLAUDE_RESTORE_FAILED,
            Self::ClaudeDesktop => codes::CLAUDE_DESKTOP_RESTORE_FAILED,
            Self::Codex => codes::CODEX_RESTORE_FAILED,
            Self::OpenCode => codes::OPENCODE_RESTORE_FAILED,
            Self::AtomCode => codes::ATOMCODE_RESTORE_FAILED,
            Self::Gemini => codes::GEMINI_RESTORE_FAILED,
            Self::KimiCli => codes::KIMI_RESTORE_FAILED,
            Self::GrokBuild => codes::GROK_RESTORE_FAILED,
            Self::DeepseekHarness => codes::DSH_RESTORE_FAILED,
            Self::CodeLeveler => codes::LEVELER_RESTORE_FAILED,
        }
    }

    /// 接入会读写的配置文件;家目录不可用时为空。
    pub fn config_paths(self) -> Vec<(&'static str, PathBuf)> {
        match self {
            Self::ClaudeCode => claude_code::snapshot_paths(),
            Self::ClaudeDesktop => claude_desktop::snapshot_paths(),
            Self::Codex => codex::snapshot_paths(),
            Self::OpenCode => opencode::snapshot_paths(),
            Self::AtomCode => atomcode::snapshot_paths(),
            Self::Gemini => gemini_cli::snapshot_paths(),
            Self::KimiCli => kimi_cli::snapshot_paths(),
            Self::GrokBuild => grok_build::snapshot_paths(),
            Self::DeepseekHarness => deepseek_harness::snapshot_paths(),
            Self::CodeLeveler => codeleveler::snapshot_paths(),
        }
    }

    pub fn read_connection(self) -> Result<ConnectionOnDisk, ConfigReadFailure> {
        match self {
            Self::ClaudeCode => claude_code::read_connection(),
            Self::ClaudeDesktop => claude_desktop::read_connection(),
            Self::Codex => codex::read_connection(),
            Self::OpenCode => opencode::read_connection(),
            Self::AtomCode => atomcode::read_connection(),
            Self::Gemini => gemini_cli::read_connection(),
            Self::KimiCli => kimi_cli::read_connection(),
            Self::GrokBuild => grok_build::read_connection(),
            Self::DeepseekHarness => deepseek_harness::read_connection(),
            Self::CodeLeveler => codeleveler::read_connection(),
        }
    }

    pub fn plan_connect(
        self,
        target: &GatewayTarget,
        options: &ConnectOptions,
    ) -> Result<ChangePlan, AppError> {
        match self {
            Self::ClaudeCode => claude_code::plan_connect(
                target,
                CLAUDE_CODE_MODEL,
                options.active_provider_type.as_deref(),
            ),
            Self::ClaudeDesktop => claude_desktop::plan_connect(target),
            Self::Codex => codex::plan_connect(target, options.legacy_deepseek),
            Self::OpenCode => opencode::plan_connect(target),
            Self::AtomCode => atomcode::plan_connect(target),
            Self::Gemini => gemini_cli::plan_connect(target, &options.default_model),
            Self::KimiCli => kimi_cli::plan_connect(target),
            Self::GrokBuild => grok_build::plan_connect(target),
            Self::DeepseekHarness => deepseek_harness::plan_connect(target),
            Self::CodeLeveler => codeleveler::plan_connect(target),
        }
    }

    /// `fallback` 是接入前的初始快照,供没有单独存官方备份的旧接入使用。
    pub fn plan_switch_to_official(
        self,
        fallback: Option<&ClientSnapshot>,
    ) -> Result<ChangePlan, AppError> {
        match self {
            Self::ClaudeCode => claude_code::plan_switch_to_official(fallback),
            Self::ClaudeDesktop => claude_desktop::plan_switch_to_official(fallback),
            Self::Codex => codex::plan_switch_to_official(fallback),
            Self::OpenCode => opencode::plan_switch_to_official(fallback),
            Self::AtomCode => atomcode::plan_switch_to_official(fallback),
            Self::Gemini => gemini_cli::plan_switch_to_official(fallback),
            Self::KimiCli => kimi_cli::plan_switch_to_official(fallback),
            Self::GrokBuild => grok_build::plan_switch_to_official(fallback),
            Self::DeepseekHarness => deepseek_harness::plan_switch_to_official(fallback),
            Self::CodeLeveler => codeleveler::plan_switch_to_official(fallback),
        }
    }

    fn connect_support(self) -> ConnectSupport {
        if self != Self::ClaudeDesktop {
            return ConnectSupport::Supported;
        }
        if claude_desktop::paths().is_err() {
            ConnectSupport::UnsupportedPlatform
        } else if claude_desktop::has_config_library() {
            ConnectSupport::Supported
        } else {
            ConnectSupport::RequiresThirdPartyMode
        }
    }

    pub fn install(self) -> ClientInstall {
        self.install_with(&|path| {
            path.is_file() || path.extension().is_some_and(|e| e == "app") && path.is_dir()
        })
    }

    fn install_with(self, exists: &dyn Fn(&Path) -> bool) -> ClientInstall {
        let program = self.program_candidates().into_iter().find(|p| exists(p));
        let has_config = || self.config_paths().iter().any(|(_, path)| path.is_file());
        let state = if program.is_some() {
            InstallState::Installed
        } else if has_config() {
            InstallState::ConfigOnly
        } else {
            InstallState::NotInstalled
        };
        ClientInstall {
            state,
            program_path: program.map(|p| p.to_string_lossy().to_string()),
        }
    }

    fn program_candidates(self) -> Vec<PathBuf> {
        let home = crate::fsutil::home_dir().ok();
        let mut candidates = Vec::new();
        for name in self.process_names() {
            let binary = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            candidates.extend(crate::agent_gateway::discovery::candidate_paths(
                None, None, &binary,
            ));
            if let Some(home) = &home {
                candidates.extend(
                    self.extra_bin_dirs()
                        .iter()
                        .map(|dir| home.join(dir).join(&binary)),
                );
            }
        }
        let app = match self {
            Self::ClaudeDesktop => Some("Claude.app"),
            Self::Codex => Some("Codex.app"),
            _ => None,
        };
        if let Some(app) = app.filter(|_| cfg!(target_os = "macos")) {
            candidates.push(Path::new("/Applications").join(app));
            candidates.extend(home.map(|home| home.join("Applications").join(app)));
        }
        candidates
    }

    pub fn registry_entry(self) -> ClientRegistryEntry {
        ClientRegistryEntry {
            id: self,
            display_name: self.display_name().to_string(),
            description: self.description().to_string(),
            icon: self.icon().to_string(),
            protocol: self.protocol(),
            connect_support: self.connect_support(),
            config_files: self
                .config_paths()
                .into_iter()
                .map(|(name, path)| ClientConfigFile {
                    name: name.to_string(),
                    exists: path.is_file(),
                    path: path.to_string_lossy().to_string(),
                })
                .collect(),
            install: self.install(),
            supports_mcp: self.supports_mcp(),
        }
    }
}

/// 接入时需要的、来自数据库的信息。
#[derive(Debug, Clone, Default)]
pub struct ConnectOptions {
    pub active_provider_type: Option<String>,
    pub default_model: String,
    pub legacy_deepseek: Option<bool>,
}

pub fn list() -> Vec<ClientRegistryEntry> {
    ALL.into_iter().map(ClientId::registry_entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};

    #[test]
    fn ids_round_trip_and_match_serialized_form() {
        for client in ALL {
            assert_eq!(ClientId::parse(client.as_str()).unwrap(), client);
            assert_eq!(
                serde_json::to_value(client).unwrap(),
                serde_json::json!(client.as_str())
            );
        }
        assert_eq!(
            ClientId::parse("claude-code").unwrap(),
            ClientId::ClaudeCode
        );
        assert_eq!(ClientId::parse("gemini_cli").unwrap(), ClientId::Gemini);
        assert!(ClientId::parse("nope").is_err());
    }

    #[test]
    fn install_state_distinguishes_program_config_and_nothing() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let client = ClientId::OpenCode;
        assert_eq!(
            client.install_with(&|_| false).state,
            InstallState::NotInstalled
        );
        let config = opencode::config_path().unwrap();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "{}").unwrap();
        assert_eq!(
            client.install_with(&|_| false).state,
            InstallState::ConfigOnly
        );
        let program = temp.join(".opencode/bin/opencode");
        let found = client.install_with(&|path| path == program);
        assert_eq!(found.state, InstallState::Installed);
        assert_eq!(found.program_path.as_deref(), program.to_str());
        cleanup(&temp);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn claude_desktop_needs_its_third_party_directory_first() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let entry = || ClientId::ClaudeDesktop.registry_entry().connect_support;
        assert_eq!(entry(), ConnectSupport::RequiresThirdPartyMode);
        let profile = claude_desktop::paths().unwrap().profile;
        std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
        assert_eq!(entry(), ConnectSupport::Supported);
        cleanup(&temp);
    }
}
