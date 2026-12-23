use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::errors::codes;
use crate::errors::AppError;
use crate::security::local_token;
use crate::storage::apply_history::ClientSnapshot;
use crate::tools::client_connection::{
    self as cc, ConfigReadFailure, ConfigValue, ConnectionOnDisk, GatewayTarget,
};
use crate::tools::client_files as cf;
use crate::tools::config_plan::{ChangePlan, PlannedFile};

/// apply 写入 settings.json `env` 的 key。restore 时:快照里有原值写回原值,没有就删除。
const OWNED_ENV_KEYS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "CLAUDE_CODE_EFFORT_LEVEL",
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
];

/// DeepSeek's official Claude Code integration recommends max reasoning effort
/// and a 768K auto-compact window (75% of its 1M context).
const DEEPSEEK_ENV_VARS: &[(&str, &str)] = &[
    ("CLAUDE_CODE_EFFORT_LEVEL", "max"),
    ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "786432"),
];

fn is_deepseek_provider(provider_type: Option<&str>) -> bool {
    provider_type.is_some_and(|pt| pt.trim().eq_ignore_ascii_case("deepseek"))
}

/// apply 为避免冲突而删除的 key。restore 时只在当前不存在时从快照补回,
/// 用户 apply 之后自己加回来的值不动。
const REMOVED_ENV_KEYS: &[&str] = &["ANTHROPIC_AUTH_TOKEN"];

/// Directory where we save the user's original settings.json.
fn saved_dir() -> PathBuf {
    local_token::token_dir().join("claude_code_official")
}

fn saved_settings_path() -> PathBuf {
    saved_dir().join("settings.json")
}

/// Check if saved official settings exist.
pub fn has_saved_official() -> bool {
    saved_settings_path().exists()
}

/// settings 文档是否由 MuxLayer 接管:`env.ANTHROPIC_API_KEY` 是本地 token。
fn doc_is_ours(doc: &Value) -> bool {
    doc.get("env")
        .and_then(|e| e.get("ANTHROPIC_API_KEY"))
        .and_then(|v| v.as_str())
        .is_some_and(cf::is_local_token)
}

/// 「切回官方」的纯函数核心:只撤销 apply 写过的 env key,其它内容(hooks /
/// permissions / mcpServers / 用户 apply 之后新增的 env)全部保留。
/// 返回是否有改动。快照缺失时照样删除我们的 key。
pub(crate) fn restore_settings_doc(current: &mut Value, snapshot: Option<&Value>) -> bool {
    if !doc_is_ours(current) {
        return false;
    }
    let snapshot = snapshot.filter(|s| !doc_is_ours(s));
    let snap_env = snapshot
        .and_then(|s| s.get("env"))
        .and_then(|e| e.as_object());
    let snapshot_had_env = snap_env.is_some();

    let Some(env) = current.get_mut("env").and_then(|e| e.as_object_mut()) else {
        return false;
    };
    for key in OWNED_ENV_KEYS {
        match snap_env.and_then(|e| e.get(*key)) {
            Some(original) => {
                env.insert((*key).to_string(), original.clone());
            }
            None => {
                env.remove(*key);
            }
        }
    }
    for key in REMOVED_ENV_KEYS {
        if env.contains_key(*key) {
            continue;
        }
        if let Some(original) = snap_env.and_then(|e| e.get(*key)) {
            env.insert((*key).to_string(), original.clone());
        }
    }
    let env_empty = env.is_empty();
    if env_empty && !snapshot_had_env {
        if let Some(obj) = current.as_object_mut() {
            obj.remove("env");
        }
    }
    true
}

fn parse_settings(content: &str, code: &'static str) -> Result<Value, AppError> {
    if content.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(content)
        .map_err(|e| AppError::new(code, format!("Cannot parse settings.json: {e}")))
}

/// 切回官方的计划:只撤销接入写过的 env。
pub fn plan_switch_to_official(fallback: Option<&ClientSnapshot>) -> Result<ChangePlan, AppError> {
    let path = settings_path()?;
    let current = cf::read_optional(&path, codes::CLAUDE_RESTORE_FAILED)?;
    let mut doc = parse_settings(
        current.as_deref().unwrap_or_default(),
        codes::CLAUDE_CONFIG_PARSE_ERROR,
    )?;
    let snapshot = cc::official_source(
        &saved_settings_path(),
        fallback,
        "settings.json",
        codes::CLAUDE_RESTORE_FAILED,
    )?
    .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let mut plan = ChangePlan::default();
    let restored = if restore_settings_doc(&mut doc, snapshot.as_ref()) {
        plan.changed_keys.push("env".to_string());
        Some(serde_json::to_string_pretty(&doc).map_err(|e| {
            AppError::new(
                codes::CLAUDE_RESTORE_FAILED,
                format!("Cannot serialize: {e}"),
            )
        })?)
    } else {
        current.clone()
    };
    plan.files = vec![PlannedFile::new(
        "settings.json",
        path,
        current,
        restored,
        None,
    )];
    Ok(plan)
}

/// settings.json 的 env 现在把 Claude Code 指向哪里。同时写了 AUTH_TOKEN 时,Claude
/// Code 以它为准发 Authorization,所以有效令牌优先取它。
pub fn read_connection() -> Result<ConnectionOnDisk, ConfigReadFailure> {
    const FILE: &str = "settings.json";
    let doc = cc::read_document(&settings_path()?)?;
    let env = |key: &str| cc::string_at(doc.as_ref(), &["env", key]).filter(|v| !v.is_empty());
    let token = match env("ANTHROPIC_AUTH_TOKEN") {
        Some(token) => ConfigValue::new(FILE, "env.ANTHROPIC_AUTH_TOKEN", Some(token)),
        None => ConfigValue::new(FILE, "env.ANTHROPIC_API_KEY", env("ANTHROPIC_API_KEY")),
    };
    Ok(ConnectionOnDisk {
        is_dedicated_slot: doc.as_ref().is_some_and(doc_is_ours),
        base_url: ConfigValue::new(FILE, "env.ANTHROPIC_BASE_URL", env("ANTHROPIC_BASE_URL")),
        url_path: "",
        token,
        selection: None,
        model: env("ANTHROPIC_MODEL"),
    })
}

const ENV_VARS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "CLAUDE_CODE_EFFORT_LEVEL",
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
];

const SHELL_PROFILES: &[&str] = &[".zshrc", ".bashrc", ".bash_profile", ".profile"];

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClaudeCodeEnvStatus {
    pub settings_path: String,
    pub settings_exists: bool,
    pub current_env: HashMap<String, String>,
    pub detected_profiles: Vec<ProfileDetection>,
    pub conflicts: Vec<String>,
    pub active_base_url: Option<String>,
    pub active_model: Option<String>,
    pub has_api_key: bool,
    pub has_auth_token: bool,
    pub has_agentgate: bool,
    pub auth_mode: String,
    pub recommendations: Vec<String>,
    pub has_saved_official: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ProfileDetection {
    pub path: String,
    pub exists: bool,
    pub has_anthropic_vars: bool,
    pub var_count: usize,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[specta(rename = "ClaudeCodeApplyConfigResult")]
pub struct ApplyConfigResult {
    pub success: bool,
    pub config_path: String,
    pub backup_path: Option<String>,
    pub changed_keys: Vec<String>,
    pub warnings: Vec<String>,
}

// ===== CC 实时状态提醒(信箱文件方式,接收端见 app::cc_notify)=====

const CC_HOOK_MARKER: &str = "agentgate-cc-notify";

/// CC 状态信箱文件:~/.claude/agentgate-cc-notify.json(与 settings.json 同目录)。
pub fn cc_notify_file() -> Result<PathBuf, AppError> {
    Ok(settings_path()?.with_file_name("agentgate-cc-notify.json"))
}

/// 信箱临时文件基础名:hook 在运行时追加 shell PID 写独占临时文件,再原子 mv
/// 成正式文件,避免接收端读到半截或多会话并发抢走同一个临时文件。
pub fn cc_notify_tmp_file() -> Result<PathBuf, AppError> {
    Ok(settings_path()?.with_file_name(".agentgate-cc-notify.tmp"))
}

/// POSIX sh 单引号转义:整体包在 `'…'` 里,内部的 `'` 写成 `'\''`。
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// hook 命令:stdin 写进程独占的临时文件后原子 mv 成信箱文件。路径做 POSIX
/// 引号转义,用户名 / 目录含空格或引号时不会拆词;临时名追加 shell 的 `$$`,
/// 避免多个 Claude Code 会话并发触发 hook 时互相抢走同一临时文件。
fn cc_hook_command(tmp: &Path, target: &Path) -> String {
    let tmp = sh_single_quote(&tmp.to_string_lossy());
    let target = sh_single_quote(&target.to_string_lossy());
    format!("t={tmp}; f=\"${{t}}.$$\"; cat > \"$f\" && mv -f \"$f\" {target}")
}

fn entry_has_marker(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|inner| {
            inner.iter().any(|c| {
                c.get("command")
                    .and_then(|cmd| cmd.as_str())
                    .is_some_and(|x| x.contains(CC_HOOK_MARKER))
            })
        })
        .unwrap_or(false)
}

/// 把 CC 状态 hook 合并/移除到 settings 文档。多个状态事件写同一信箱,
/// 后端按 hook_event_name 区分 working/waiting/done。完全不碰 env。
/// 开启时先清掉旧版(路径未加引号)的同标记 hook,再写入 `command`。
fn apply_cc_hook_in_doc(settings: &mut Value, enabled: bool, command: &str) {
    let with_matcher = ["Notification", "PreToolUse"];
    let no_matcher = ["UserPromptSubmit", "Stop"];

    if enabled {
        let hooks = match settings
            .as_object_mut()
            .map(|o| o.entry("hooks").or_insert_with(|| serde_json::json!({})))
            .and_then(|h| h.as_object_mut())
        {
            Some(h) => h,
            None => return,
        };
        for ev in with_matcher.iter().chain(no_matcher.iter()) {
            let arr = match hooks
                .entry(*ev)
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
            {
                Some(a) => a,
                None => continue,
            };
            arr.retain(|e| !entry_has_marker(e));
            let entry = if with_matcher.contains(ev) {
                serde_json::json!({ "matcher": "", "hooks": [{ "type": "command", "command": command }] })
            } else {
                serde_json::json!({ "hooks": [{ "type": "command", "command": command }] })
            };
            arr.push(entry);
        }
    } else if let Some(hooks) = settings.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for ev in with_matcher.iter().chain(no_matcher.iter()) {
            if let Some(arr) = hooks.get_mut(*ev).and_then(|n| n.as_array_mut()) {
                arr.retain(|e| !entry_has_marker(e));
            }
        }
    }
}

/// 开/关 CC 状态提醒:把 hook 写入/移除 settings.json(完全不碰 env)。
///
/// Windows:仓库内没有 Claude Code 在 Windows 上用哪个 shell 执行 hook 的可靠依据
/// (cmd / PowerShell 下 `cat` / `mv` 与单引号语义都不成立),写进去只会是坏 hook,
/// 因此开启时明确返回不支持;关闭(清理旧 hook)仍然允许。
pub fn set_cc_hook(enabled: bool) -> Result<(), String> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    if enabled && cfg!(windows) {
        return Err("Claude Code 状态提醒 hook 暂不支持 Windows".to_string());
    }
    let path = settings_path().map_err(|e| e.message)?;
    let content = crate::fsutil::read_config_or_empty(&path)
        .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let mut settings: Value = if content.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(&content).map_err(|e| format!("settings.json 解析失败: {e}"))?
    };
    let command = cc_hook_command(
        &cc_notify_tmp_file().map_err(|e| e.message)?,
        &cc_notify_file().map_err(|e| e.message)?,
    );
    apply_cc_hook_in_doc(&mut settings, enabled, &command);
    let serialized = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    cf::write_verified(
        &path,
        serialized.as_bytes(),
        None,
        codes::CLAUDE_CONFIG_WRITE_FAILED,
    )
    .map_err(|e| e.message)
}

/// 菜单勾选态:settings.json 里任一 CC 事件存在我们的 hook 即为开。
pub fn cc_hook_enabled() -> bool {
    let Ok(path) = settings_path() else {
        return false;
    };
    let Ok(content) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&content) else {
        return false;
    };
    let Some(hooks) = v.get("hooks") else {
        return false;
    };
    ["Notification", "PreToolUse", "UserPromptSubmit", "Stop"]
        .iter()
        .any(|ev| {
            hooks
                .get(*ev)
                .and_then(|n| n.as_array())
                .is_some_and(|arr| arr.iter().any(entry_has_marker))
        })
}

pub fn settings_path() -> Result<PathBuf, AppError> {
    Ok(crate::fsutil::home_dir()?
        .join(".claude")
        .join("settings.json"))
}

pub fn snapshot_paths() -> Vec<(&'static str, PathBuf)> {
    settings_path()
        .map(|p| vec![("settings.json", p)])
        .unwrap_or_default()
}

pub fn detect_env() -> ClaudeCodeEnvStatus {
    // 只读探测:家目录不可用时路径为空,按「不存在」展示。
    let home = crate::fsutil::home_dir().unwrap_or_default();

    let sp = settings_path().unwrap_or_default();
    let sp_str = sp.to_string_lossy().to_string();
    let settings_exists = sp.is_file();

    // 结构化识别:只看 env.ANTHROPIC_API_KEY 是否是本地 token,
    // permissions / MCP 名 / 其它字段里出现 ag_local_ 文本不算接入。
    let has_agentgate = settings_exists
        && std::fs::read_to_string(&sp)
            .ok()
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .is_some_and(|doc| doc_is_ours(&doc));

    // Current process env (masked)
    let mut current_env = HashMap::new();
    for var in ENV_VARS {
        if let Ok(val) = std::env::var(var) {
            let masked = if var.contains("KEY") || var.contains("TOKEN") {
                mask_value(&val)
            } else {
                val
            };
            current_env.insert(var.to_string(), masked);
        }
    }

    // Shell profiles
    let mut detected_profiles = Vec::new();
    for profile in SHELL_PROFILES {
        let path = home.join(profile);
        let exists = path.exists();
        let (has_vars, var_count) = if exists {
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let count = ENV_VARS.iter().filter(|v| content.contains(*v)).count();
            (count > 0, count)
        } else {
            (false, 0)
        };
        detected_profiles.push(ProfileDetection {
            path: path.to_string_lossy().to_string(),
            exists,
            has_anthropic_vars: has_vars,
            var_count,
        });
    }

    // Conflicts
    let mut conflicts = Vec::new();
    let has_api_key = std::env::var("ANTHROPIC_API_KEY").is_ok();
    let has_auth_token = std::env::var("ANTHROPIC_AUTH_TOKEN").is_ok();
    if has_api_key && has_auth_token {
        conflicts.push("BOTH_API_KEY_AND_AUTH_TOKEN: Both are set. Claude Code may use AUTH_TOKEN preferentially.".to_string());
    }

    let active_base_url = std::env::var("ANTHROPIC_BASE_URL").ok();
    let active_model = std::env::var("ANTHROPIC_MODEL").ok();

    let mut recommendations = Vec::new();
    if !has_api_key && !has_auth_token && !has_agentgate {
        recommendations
            .push("No credentials found. Apply MuxLayer config to set up Claude Code.".to_string());
    }
    if has_api_key && has_auth_token {
        recommendations.push(
            "Remove one of ANTHROPIC_API_KEY or ANTHROPIC_AUTH_TOKEN to avoid conflicts."
                .to_string(),
        );
    }

    ClaudeCodeEnvStatus {
        settings_path: sp_str,
        settings_exists,
        current_env,
        detected_profiles,
        conflicts,
        active_base_url,
        active_model,
        has_api_key,
        has_auth_token,
        has_agentgate,
        auth_mode: "inline_token".to_string(),
        recommendations,
        has_saved_official: has_saved_official(),
    }
}

pub fn apply_config_for_provider(
    host: &str,
    port: i64,
    model: &str,
    provider_type: Option<&str>,
) -> Result<ApplyConfigResult, AppError> {
    apply_config_inner(host, port, model, provider_type)
}

#[cfg(test)]
pub fn apply_config(host: &str, port: i64, model: &str) -> Result<ApplyConfigResult, AppError> {
    apply_config_inner(host, port, model, None)
}

/// 接入计划:只改 settings.json 的 env。
pub fn plan_connect(
    target: &GatewayTarget,
    model: &str,
    provider_type: Option<&str>,
) -> Result<ChangePlan, AppError> {
    let sp = settings_path()?;
    let mut plan = ChangePlan::default();

    // 读不出来(权限 / 编码)直接失败,绝不拿空内容覆盖。
    let current = cf::read_optional(&sp, codes::CLAUDE_CONFIG_WRITE_FAILED)?;
    let mut doc = parse_settings(
        current.as_deref().unwrap_or_default(),
        codes::CLAUDE_CONFIG_PARSE_ERROR,
    )?;
    if !doc.is_object() {
        return Err(AppError::new(
            codes::CLAUDE_CONFIG_PARSE_ERROR,
            "settings.json root is not an object",
        ));
    }

    // 已经是我们接管的配置就不再备份,否则会把接管后的值存成「官方」。
    // settings.json 不存在时会删除旧备份,避免 restore 复活陈旧值。
    let saved = if doc_is_ours(&doc) {
        cf::read_optional(&saved_settings_path(), codes::CLAUDE_SAVE_FAILED)?
    } else {
        plan.own_backups.push(cc::own_backup(
            &saved_settings_path(),
            current.as_deref(),
            codes::CLAUDE_SAVE_FAILED,
        )?);
        current.clone()
    };
    let has_saved = saved.is_some();
    // 官方配置的 env 原值，切换非 DeepSeek provider 时按原值还原。
    let saved_env: Option<serde_json::Map<String, Value>> = saved
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("env").and_then(|e| e.as_object()).cloned());

    if doc.get("env").is_none() {
        doc["env"] = serde_json::json!({});
    }

    let env = doc["env"].as_object_mut().ok_or_else(|| {
        AppError::new(
            codes::CLAUDE_CONFIG_PARSE_ERROR,
            "env field is not an object",
        )
    })?;

    env.insert(
        "ANTHROPIC_BASE_URL".to_string(),
        serde_json::json!(target.url("")),
    );
    env.insert(
        "ANTHROPIC_API_KEY".to_string(),
        serde_json::json!(target.token),
    );
    env.insert("ANTHROPIC_MODEL".to_string(), serde_json::json!(model));
    env.insert(
        "ANTHROPIC_DEFAULT_SONNET_MODEL".to_string(),
        serde_json::json!(model),
    );
    env.insert(
        "ANTHROPIC_DEFAULT_OPUS_MODEL".to_string(),
        serde_json::json!(model),
    );
    env.insert(
        "ANTHROPIC_DEFAULT_HAIKU_MODEL".to_string(),
        serde_json::json!(model),
    );

    if is_deepseek_provider(provider_type) {
        for (key, value) in DEEPSEEK_ENV_VARS {
            env.insert((*key).to_string(), serde_json::json!(value));
        }
    } else {
        // 切换非 DeepSeek provider 时，撤掉我方写入的 DeepSeek env；
        // 若官方快照里原本有用户手写值，恢复原值而不是直接删掉。
        for (key, value) in DEEPSEEK_ENV_VARS {
            if env.get(*key).and_then(|v| v.as_str()) == Some(*value) {
                match saved_env
                    .as_ref()
                    .and_then(|e| e.get(*key))
                    .and_then(|v| v.as_str())
                {
                    Some(original) => {
                        env.insert((*key).to_string(), serde_json::json!(original));
                    }
                    None => {
                        env.remove(*key);
                    }
                }
            }
        }
    }

    if env.remove("ANTHROPIC_AUTH_TOKEN").is_some() {
        plan.warnings.push(
            "Removed ANTHROPIC_AUTH_TOKEN to avoid conflict with ANTHROPIC_API_KEY".to_string(),
        );
    }

    let new_content = serde_json::to_string_pretty(&doc).map_err(|e| {
        AppError::new(
            codes::CLAUDE_CONFIG_WRITE_FAILED,
            format!("Cannot serialize: {e}"),
        )
    })?;

    if has_saved {
        plan.warnings
            .push("Original settings saved. Use toggle to switch back.".to_string());
    }
    plan.changed_keys = vec![
        "ANTHROPIC_BASE_URL".to_string(),
        "ANTHROPIC_API_KEY".to_string(),
        "ANTHROPIC_MODEL".to_string(),
    ];
    // settings.json 里带着 gateway token → 0600。
    plan.files = vec![PlannedFile::new(
        "settings.json",
        sp,
        current,
        Some(new_content),
        Some(cf::SECRET_FILE_MODE),
    )];
    Ok(plan)
}

fn apply_config_inner(
    host: &str,
    port: i64,
    model: &str,
    provider_type: Option<&str>,
) -> Result<ApplyConfigResult, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    let token = cf::gateway_token("Claude Code", codes::CLAUDE_TOKEN_UNAVAILABLE)?;
    let plan = plan_connect(
        &GatewayTarget::new(host, port, &token),
        model,
        provider_type,
    )?;
    plan.commit(codes::CLAUDE_CONFIG_WRITE_FAILED)?;
    Ok(ApplyConfigResult {
        success: true,
        config_path: settings_path()?.to_string_lossy().to_string(),
        backup_path: None,
        changed_keys: plan.changed_keys,
        warnings: plan.warnings,
    })
}

pub fn toggle_provider_for_provider(
    host: &str,
    port: i64,
    model: &str,
    provider_type: Option<&str>,
) -> Result<ToggleResult, AppError> {
    toggle_provider_inner(host, port, model, provider_type)
}

/// Toggle between AgentGate and official config.
#[cfg(test)]
pub fn toggle_provider(host: &str, port: i64, model: &str) -> Result<ToggleResult, AppError> {
    toggle_provider_inner(host, port, model, None)
}

fn toggle_provider_inner(
    host: &str,
    port: i64,
    model: &str,
    provider_type: Option<&str>,
) -> Result<ToggleResult, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    let status = detect_env();
    let config_path = settings_path()?.to_string_lossy().to_string();

    if status.has_agentgate {
        // Switching TO official: surgically undo only what apply wrote.
        plan_switch_to_official(None)?.commit(codes::CLAUDE_RESTORE_FAILED)?;
        Ok(ToggleResult {
            success: true,
            new_provider: "official".to_string(),
            config_path,
        })
    } else {
        // Switching TO agentgate: save current, apply agentgate
        apply_config_inner(host, port, model, provider_type)?;
        Ok(ToggleResult {
            success: true,
            new_provider: "agentgate".to_string(),
            config_path,
        })
    }
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[specta(rename = "ClaudeCodeToggleResult")]
pub struct ToggleResult {
    pub success: bool,
    pub new_provider: String,
    pub config_path: String,
}

pub fn open_config() -> Result<(), AppError> {
    let sp = settings_path()?;
    if !sp.exists() {
        return Err(AppError::new(
            codes::CLAUDE_CONFIG_NOT_FOUND,
            "Claude Code settings.json does not exist",
        ));
    }
    open::that(&sp).map_err(|e| {
        AppError::new(
            codes::CLAUDE_CONFIG_OPEN_FAILED,
            format!("Failed to open: {e}"),
        )
    })
}

pub fn generate_env_snippet_for_provider(
    host: &str,
    port: i64,
    model: &str,
    provider_type: Option<&str>,
) -> String {
    let masked = cf::masked_token_for_snippet();
    let mut snippet = format!(
        r#"export ANTHROPIC_BASE_URL="http://{host}:{port}"
export ANTHROPIC_API_KEY="{masked}"
export ANTHROPIC_MODEL="{model}"
export ANTHROPIC_DEFAULT_SONNET_MODEL="{model}"
export ANTHROPIC_DEFAULT_OPUS_MODEL="{model}"
export ANTHROPIC_DEFAULT_HAIKU_MODEL="{model}"#
    );
    if is_deepseek_provider(provider_type) {
        for (key, value) in DEEPSEEK_ENV_VARS {
            snippet.push_str(&format!("\nexport {key}=\"{value}\""));
        }
    }
    snippet.push_str("\nunset ANTHROPIC_AUTH_TOKEN");
    snippet
}

#[cfg(test)]
pub fn generate_env_snippet(host: &str, port: i64, model: &str) -> String {
    generate_env_snippet_for_provider(host, port, model, None)
}

pub(crate) fn mask_value(val: &str) -> String {
    if val.len() <= 8 {
        "*".repeat(val.len())
    } else {
        let prefix = &val[..4];
        let suffix = &val[val.len() - 4..];
        format!("{prefix}****{suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};

    fn sp() -> PathBuf {
        settings_path().unwrap()
    }

    fn read_json(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    const OFFICIAL_SETTINGS: &str = r#"{"env":{"ANTHROPIC_BASE_URL":"https://corp-proxy.example.com","ANTHROPIC_AUTH_TOKEN":"corp-token","DISABLE_TELEMETRY":"1"},"permissions":{"allow":["Bash(ls)"]}}"#;

    fn user_edits_after_apply() {
        let mut doc = read_json(&sp());
        doc["hooks"] =
            serde_json::json!({"Stop":[{"hooks":[{"type":"command","command":"say done"}]}]});
        doc["env"]["MY_NEW_VAR"] = serde_json::json!("keep");
        std::fs::write(sp(), serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    }

    #[test]
    fn toggle_back_keeps_user_additions_and_restores_overwritten_env() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(sp().parent().unwrap()).unwrap();
        std::fs::write(sp(), OFFICIAL_SETTINGS).unwrap();
        apply_config("127.0.0.1", 9090, "model").unwrap();
        user_edits_after_apply();

        let result = toggle_provider("127.0.0.1", 9090, "model").unwrap();
        assert_eq!(result.new_provider, "official");
        let doc = read_json(&sp());
        // 用户 apply 之后的新增保留
        assert_eq!(doc["hooks"]["Stop"][0]["hooks"][0]["command"], "say done");
        assert_eq!(doc["env"]["MY_NEW_VAR"], "keep");
        assert_eq!(doc["permissions"]["allow"][0], "Bash(ls)");
        // 被覆盖 / 删除的原值回来
        assert_eq!(
            doc["env"]["ANTHROPIC_BASE_URL"],
            "https://corp-proxy.example.com"
        );
        assert_eq!(doc["env"]["ANTHROPIC_AUTH_TOKEN"], "corp-token");
        assert_eq!(doc["env"]["DISABLE_TELEMETRY"], "1");
        // 我们写的 key 消失
        for k in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
        ] {
            assert!(doc["env"].get(k).is_none(), "{k} should be removed");
        }
        assert!(!detect_env().has_agentgate);
        cleanup(&temp);
    }

    #[test]
    fn toggle_back_without_snapshot_removes_only_our_keys() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply_config("127.0.0.1", 9090, "model").unwrap();
        user_edits_after_apply();
        std::fs::remove_dir_all(saved_dir()).ok();
        let result = toggle_provider("127.0.0.1", 9090, "model").unwrap();
        assert_eq!(result.new_provider, "official");
        let doc = read_json(&sp());
        assert_eq!(doc["hooks"]["Stop"][0]["hooks"][0]["command"], "say done");
        assert_eq!(doc["env"]["MY_NEW_VAR"], "keep");
        assert!(doc["env"].get("ANTHROPIC_API_KEY").is_none());
        assert!(doc["env"].get("ANTHROPIC_BASE_URL").is_none());
        cleanup(&temp);
    }

    /// settings.json 不存在时 apply 也要清掉旧备份(与 cf::backup_file 一致),
    /// 否则切回官方会把几个月前的 BASE_URL / key 复活。
    #[test]
    fn apply_without_settings_drops_stale_backup_so_restore_does_not_resurrect_it() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(saved_dir()).unwrap();
        std::fs::write(
            saved_settings_path(),
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://stale.example","ANTHROPIC_API_KEY":"sk-stale","ANTHROPIC_AUTH_TOKEN":"stale-token"}}"#,
        )
        .unwrap();
        assert!(!sp().exists());
        apply_config("127.0.0.1", 9090, "model").unwrap();
        let result = toggle_provider("127.0.0.1", 9090, "model").unwrap();
        assert_eq!(result.new_provider, "official");
        let raw = std::fs::read_to_string(sp()).unwrap();
        assert!(!raw.contains("stale"), "stale backup resurrected:\n{raw}");
        assert!(!raw.contains("ag_local_"));
        cleanup(&temp);
    }

    #[test]
    fn detect_ignores_token_text_outside_env_api_key() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(sp().parent().unwrap()).unwrap();
        std::fs::write(
            sp(),
            r#"{"permissions":{"allow":["Bash(echo ag_local_decoy)"]},"mcpServers":{"agentgate-docs":{}}}"#,
        )
        .unwrap();
        assert!(!detect_env().has_agentgate);
        cleanup(&temp);
    }

    #[test]
    fn apply_refuses_to_overwrite_unreadable_settings() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(sp().parent().unwrap()).unwrap();
        let original: &[u8] = b"{\"env\":{}} \xff";
        std::fs::write(sp(), original).unwrap();
        assert!(apply_config("127.0.0.1", 9090, "model").is_err());
        assert_eq!(std::fs::read(sp()).unwrap(), original);
        cleanup(&temp);
    }

    #[cfg(unix)]
    #[test]
    fn apply_writes_settings_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply_config("127.0.0.1", 9090, "model").unwrap();
        let mode = std::fs::metadata(sp()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        cleanup(&temp);
    }

    #[test]
    fn cc_hook_command_quotes_paths_for_posix_sh() {
        let cmd = cc_hook_command(
            std::path::Path::new("/Users/Jane Doe/.claude/.agentgate-cc-notify.tmp"),
            std::path::Path::new("/Users/Jane Doe/.claude/agentgate-cc-notify.json"),
        );
        assert_eq!(
            cmd,
            "t='/Users/Jane Doe/.claude/.agentgate-cc-notify.tmp'; f=\"${t}.$$\"; cat > \"$f\" && mv -f \"$f\" '/Users/Jane Doe/.claude/agentgate-cc-notify.json'"
        );
        let tricky = cc_hook_command(
            std::path::Path::new("/tmp/it's/a.tmp"),
            std::path::Path::new("/tmp/it's/agentgate-cc-notify.json"),
        );
        assert!(tricky.contains("'/tmp/it'\\''s/a.tmp'"), "got {tricky}");
    }

    #[cfg(unix)]
    #[test]
    fn cc_hook_command_isolates_concurrent_processes() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let dir =
            std::env::temp_dir().join(format!("agentgate-cc-hook-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join(".agentgate-cc-notify.tmp");
        let target = dir.join("agentgate-cc-notify.json");
        let cmd = cc_hook_command(&tmp, &target);

        // First hook blocks inside `cat` with its stdin still open.
        let mut first = Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let started = Instant::now();
        loop {
            let created = std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with(".agentgate-cc-notify.tmp")
                });
            if created {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "first hook never created its temporary file"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let mut second = Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        second
            .stdin
            .take()
            .unwrap()
            .write_all(b"{\"n\":2}")
            .unwrap();
        let second_out = second.wait_with_output().unwrap();

        first.stdin.take().unwrap().write_all(b"{\"n\":1}").unwrap();
        let first_out = first.wait_with_output().unwrap();

        assert!(
            second_out.status.success(),
            "second hook failed: {}",
            String::from_utf8_lossy(&second_out.stderr)
        );
        assert!(
            first_out.status.success(),
            "concurrent hook failed: {}",
            String::from_utf8_lossy(&first_out.stderr)
        );
        let content = std::fs::read_to_string(&target).unwrap();
        assert!(
            content == "{\"n\":1}" || content == "{\"n\":2}",
            "unexpected mailbox content: {content}"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "agentgate-cc-notify.json")
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cc_hook_enable_replaces_stale_unquoted_hook() {
        let mut doc = serde_json::json!({"hooks":{"Stop":[
            {"hooks":[{"type":"command","command":"cat > /old/.agentgate-cc-notify.tmp && mv /old/.agentgate-cc-notify.tmp /old/agentgate-cc-notify.json"}]},
            {"hooks":[{"type":"command","command":"say done"}]}
        ]}});
        apply_cc_hook_in_doc(
            &mut doc,
            true,
            "cat > 'x' && mv 'x' 'agentgate-cc-notify.json'",
        );
        let stop = doc["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert!(stop.iter().any(|e| e["hooks"][0]["command"] == "say done"));
        assert!(stop
            .iter()
            .any(|e| e["hooks"][0]["command"] == "cat > 'x' && mv 'x' 'agentgate-cc-notify.json'"));
    }

    #[test]
    fn test_generate_env_snippet_format() {
        let snippet = generate_env_snippet("127.0.0.1", 9090, "claude-sonnet");
        assert!(snippet.contains("export ANTHROPIC_BASE_URL=\"http://127.0.0.1:9090\""));
        assert!(snippet.contains("export ANTHROPIC_MODEL=\"claude-sonnet\""));
        assert!(snippet.contains("unset ANTHROPIC_AUTH_TOKEN"));
    }

    #[test]
    fn test_mask_value_short() {
        assert_eq!(mask_value("abc"), "***");
        assert_eq!(mask_value("abcdefgh"), "********");
    }

    #[test]
    fn test_mask_value_long() {
        let val = "sk-abcdefghijklmnopqrstuvwxyz";
        let masked = mask_value(val);
        assert!(masked.starts_with("sk-a"));
        assert!(masked.ends_with("wxyz"));
        assert!(masked.contains("****"));
    }

    #[test]
    fn test_apply_config_creates_new_file() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let result = apply_config("127.0.0.1", 9090, "claude-model").unwrap();
        assert!(result.success);
        assert!(settings_path().unwrap().exists());
        let content = std::fs::read_to_string(settings_path().unwrap()).unwrap();
        assert!(content.contains("ANTHROPIC_BASE_URL"));
        assert!(content.contains("ANTHROPIC_API_KEY"));
        assert!(content.contains("claude-model"));
        cleanup(&temp);
    }

    #[test]
    fn test_apply_saves_and_toggle_restores() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        // Pre-create settings with official config
        std::fs::create_dir_all(settings_path().unwrap().parent().unwrap()).unwrap();
        std::fs::write(
            settings_path().unwrap(),
            r#"{"env":{"ANTHROPIC_API_KEY":"sk-real"}}"#,
        )
        .unwrap();
        // Apply agentgate
        apply_config("127.0.0.1", 9090, "model").unwrap();
        let content = std::fs::read_to_string(settings_path().unwrap()).unwrap();
        assert!(content.contains("ag_local_"));
        assert!(has_saved_official());
        // Toggle back to official
        let result = toggle_provider("127.0.0.1", 9090, "model").unwrap();
        assert_eq!(result.new_provider, "official");
        let content = std::fs::read_to_string(settings_path().unwrap()).unwrap();
        assert!(content.contains("sk-real"));
        // Toggle to agentgate again
        let result = toggle_provider("127.0.0.1", 9090, "model").unwrap();
        assert_eq!(result.new_provider, "agentgate");
        let content = std::fs::read_to_string(settings_path().unwrap()).unwrap();
        assert!(content.contains("ag_local_"));
        cleanup(&temp);
    }

    #[test]
    fn deepseek_apply_sets_native_effort_and_compact_window_env() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply_config_for_provider("127.0.0.1", 9090, "claude-sonnet-4-7", Some("deepseek"))
            .unwrap();
        let doc = read_json(&sp());
        assert_eq!(doc["env"]["CLAUDE_CODE_EFFORT_LEVEL"], "max");
        assert_eq!(doc["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "786432");

        // Toggle back to official config must remove the envs we added.
        let result =
            toggle_provider_for_provider("127.0.0.1", 9090, "claude-sonnet-4-7", Some("deepseek"))
                .unwrap();
        assert_eq!(result.new_provider, "official");
        let doc = read_json(&sp());
        assert!(doc["env"].get("CLAUDE_CODE_EFFORT_LEVEL").is_none());
        assert!(doc["env"].get("CLAUDE_CODE_AUTO_COMPACT_WINDOW").is_none());
        cleanup(&temp);
    }

    #[test]
    fn switching_to_non_deepseek_provider_restores_saved_custom_env() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(sp().parent().unwrap()).unwrap();
        std::fs::write(
            sp(),
            r#"{"env":{"CLAUDE_CODE_EFFORT_LEVEL":"low","CLAUDE_CODE_AUTO_COMPACT_WINDOW":"123456"}}"#,
        )
        .unwrap();
        apply_config_for_provider("127.0.0.1", 9090, "claude-sonnet-4-7", Some("deepseek"))
            .unwrap();
        let doc = read_json(&sp());
        assert_eq!(doc["env"]["CLAUDE_CODE_EFFORT_LEVEL"], "max");
        // 切到非 DeepSeek provider 重新 apply：恢复用户原本手写的值。
        apply_config_for_provider("127.0.0.1", 9090, "claude-sonnet-4-7", Some("openai")).unwrap();
        let doc = read_json(&sp());
        assert_eq!(doc["env"]["CLAUDE_CODE_EFFORT_LEVEL"], "low");
        assert_eq!(doc["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "123456");
        cleanup(&temp);
    }

    #[test]
    fn non_deepseek_apply_does_not_set_deepseek_env() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply_config_for_provider("127.0.0.1", 9090, "claude-sonnet-4-7", Some("openai")).unwrap();
        let doc = read_json(&sp());
        assert!(doc["env"].get("CLAUDE_CODE_EFFORT_LEVEL").is_none());
        assert!(doc["env"].get("CLAUDE_CODE_AUTO_COMPACT_WINDOW").is_none());
        cleanup(&temp);
    }

    #[test]
    fn deepseek_env_snippet_includes_native_settings() {
        let snippet = generate_env_snippet_for_provider(
            "127.0.0.1",
            9090,
            "claude-sonnet-4-7",
            Some("deepseek"),
        );
        assert!(snippet.contains("CLAUDE_CODE_EFFORT_LEVEL=\"max\""));
        assert!(snippet.contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=\"786432\""));
        let generic = generate_env_snippet_for_provider(
            "127.0.0.1",
            9090,
            "claude-sonnet-4-7",
            Some("openai"),
        );
        assert!(!generic.contains("CLAUDE_CODE_EFFORT_LEVEL"));
    }

    #[test]
    fn test_apply_config_removes_auth_token() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(settings_path().unwrap().parent().unwrap()).unwrap();
        std::fs::write(
            settings_path().unwrap(),
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"secret"}}"#,
        )
        .unwrap();
        let result = apply_config("127.0.0.1", 9090, "model").unwrap();
        assert!(result.success);
        assert!(result
            .warnings
            .iter()
            .any(|w| w.contains("ANTHROPIC_AUTH_TOKEN")));
        let content = std::fs::read_to_string(settings_path().unwrap()).unwrap();
        assert!(!content.contains("ANTHROPIC_AUTH_TOKEN"));
        cleanup(&temp);
    }
}
