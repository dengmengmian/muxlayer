use std::path::PathBuf;

use serde::Serialize;
use serde_json::Value;

use crate::errors::codes;
use crate::errors::AppError;
use crate::security::local_token;
use crate::storage::apply_history::ClientSnapshot;
use crate::tools::client_connection::{
    self as cc, ConfigReadFailure, ConfigValue, ConnectionOnDisk, GatewayTarget, Selection,
};
use crate::tools::client_files as cf;
use crate::tools::config_plan::{ChangePlan, PlannedFile};

const AGENTGATE_MODEL: &str = "openai/muxlayer";
/// `AGENTGATE_MODEL` 去掉供应商前缀,也是 `provider.openai.models` 里的键。
const MODEL_ID: &str = "muxlayer";

pub fn config_path() -> Result<PathBuf, AppError> {
    Ok(crate::fsutil::home_dir()?
        .join(".config")
        .join("opencode")
        .join("opencode.json"))
}

fn saved_config_path() -> PathBuf {
    local_token::token_dir()
        .join("opencode_official")
        .join("opencode.json")
}

pub fn snapshot_paths() -> Vec<(&'static str, PathBuf)> {
    config_path()
        .map(|p| vec![("opencode.json", p)])
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct OpenCodeConfigStatus {
    pub config_path: String,
    pub exists: bool,
    pub has_agentgate: bool,
    pub current_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[specta(rename = "OpenCodeApplyConfigResult")]
pub struct ApplyConfigResult {
    pub success: bool,
    pub config_path: String,
    pub changed_keys: Vec<String>,
    pub warnings: Vec<String>,
}

/// 结构化识别:`provider.openai.options.apiKey` 是本地 token。
/// MCP 名 / 其它字段里出现 muxlayer / agentgate 字样不算接入。
fn doc_is_ours(doc: &Value) -> bool {
    doc.pointer("/provider/openai/options/apiKey")
        .and_then(|v| v.as_str())
        .is_some_and(cf::is_local_token)
}

pub fn detect() -> OpenCodeConfigStatus {
    // 只读探测:家目录不可用时路径为空,按「不存在」展示。
    let path = config_path().unwrap_or_default();
    let path_str = path.to_string_lossy().to_string();
    let exists = path.is_file();

    let (has_agentgate, current_model) = if exists {
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        let doc = serde_json::from_str::<Value>(&content).ok();
        let has_ag = doc.as_ref().is_some_and(doc_is_ours);
        let model = doc
            .as_ref()
            .and_then(|v| v.get("model")?.as_str().map(String::from));
        (has_ag, model)
    } else {
        (false, None)
    };

    OpenCodeConfigStatus {
        config_path: path_str,
        exists,
        has_agentgate,
        current_model,
    }
}

pub fn generate_snippet(host: &str, port: i64) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "model": AGENTGATE_MODEL,
        "provider": {
            "openai": {
                "options": {
                    "apiKey": "<ag_local_token>",
                    "baseURL": format!("http://{host}:{port}/v1")
                },
                "models": { MODEL_ID: model_entry() }
            }
        }
    }))
    .unwrap_or_default()
}

/// OpenCode 只认自己模型表里或配置里声明过的模型,不声明会报 Model not found。
fn model_entry() -> Value {
    serde_json::json!({ "name": "MuxLayer" })
}

/// 取 `parent[key]` 的对象;不存在或不是对象时替换成空对象。
fn object_entry<'a>(
    parent: &'a mut serde_json::Map<String, Value>,
    key: &str,
) -> &'a mut serde_json::Map<String, Value> {
    let entry = parent
        .entry(key.to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !entry.is_object() {
        *entry = serde_json::json!({});
    }
    entry
        .as_object_mut()
        .expect("entry was just normalised to an object")
}

fn parse_config(content: &str) -> Result<Value, AppError> {
    if content.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(content).map_err(|e| {
        AppError::new(
            codes::OPENCODE_CONFIG_PARSE_ERROR,
            format!("Cannot parse opencode.json: {e}"),
        )
    })
}

/// 接入计划:顶层 `model`、`provider.openai.options` 的两个字段和我们的模型声明。
pub fn plan_connect(target: &GatewayTarget) -> Result<ChangePlan, AppError> {
    let path = config_path()?;
    // 读不出来(权限 / 编码)直接失败,绝不拿空内容覆盖。
    let current = cf::read_optional(&path, codes::OPENCODE_CONFIG_WRITE_FAILED)?;
    let mut doc = parse_config(current.as_deref().unwrap_or_default())?;
    let mut own_backups = Vec::new();
    if !doc_is_ours(&doc) {
        own_backups.push(cc::own_backup(
            &saved_config_path(),
            current.as_deref(),
            codes::OPENCODE_CONFIG_WRITE_FAILED,
        )?);
    }
    let root = doc.as_object_mut().ok_or_else(|| {
        AppError::new(
            codes::OPENCODE_CONFIG_PARSE_ERROR,
            "opencode.json root must be an object",
        )
    })?;

    // Set model
    root.insert("model".to_string(), serde_json::json!(AGENTGATE_MODEL));

    // 只 upsert 我们拥有的两个 options 字段和一条模型声明;
    // 用户的 anthropic / ollama / 自定义 provider 以及 openai 下的其它字段保留。
    let openai = object_entry(object_entry(root, "provider"), "openai");
    object_entry(openai, "models")
        .entry(MODEL_ID)
        .or_insert_with(model_entry);
    let options = object_entry(openai, "options");
    options.insert("apiKey".to_string(), serde_json::json!(target.token));
    options.insert("baseURL".to_string(), serde_json::json!(target.url("/v1")));

    let new_content = serde_json::to_string_pretty(&doc).map_err(|e| {
        AppError::new(
            codes::OPENCODE_CONFIG_WRITE_FAILED,
            format!("Cannot serialize: {e}"),
        )
    })?;

    Ok(ChangePlan {
        own_backups,
        changed_keys: vec![
            "model".to_string(),
            "provider.openai.options.apiKey".to_string(),
            "provider.openai.options.baseURL".to_string(),
            format!("provider.openai.models.{MODEL_ID}"),
        ],
        // opencode.json 里带着 gateway token → 0600。
        files: vec![PlannedFile::new(
            "opencode.json",
            path,
            current,
            Some(format!("{new_content}\n")),
            Some(cf::SECRET_FILE_MODE),
        )],
        ..Default::default()
    })
}

pub fn apply(host: &str, port: i64) -> Result<ApplyConfigResult, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    let token = cf::gateway_token("OpenCode", codes::OPENCODE_TOKEN_UNAVAILABLE)?;
    let plan = plan_connect(&GatewayTarget::new(host, port, &token))?;
    plan.commit(codes::OPENCODE_CONFIG_WRITE_FAILED)?;
    Ok(ApplyConfigResult {
        success: true,
        config_path: config_path()?.to_string_lossy().to_string(),
        changed_keys: plan.changed_keys,
        warnings: plan.warnings,
    })
}

/// 切回官方的计划:只撤销接入写过的值,空掉的父对象一并清理。
pub fn plan_switch_to_official(fallback: Option<&ClientSnapshot>) -> Result<ChangePlan, AppError> {
    let code = codes::OPENCODE_RESTORE_FAILED;
    let path = config_path()?;
    let current = cf::read_optional(&path, code)?;
    let mut doc = parse_config(current.as_deref().unwrap_or_default())?;
    let official = cc::official_source(&saved_config_path(), fallback, "opencode.json", code)?
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(|doc| !doc_is_ours(doc));
    let mut restored = current.clone();
    if doc_is_ours(&doc) {
        restore_doc(&mut doc, official.as_ref());
        let text = serde_json::to_string_pretty(&doc)
            .map_err(|e| AppError::new(code, format!("Cannot serialize: {e}")))?;
        restored = Some(format!("{text}\n"));
    }
    Ok(ChangePlan {
        changed_keys: vec![
            "model".into(),
            "provider.openai.options".into(),
            format!("provider.openai.models.{MODEL_ID}"),
        ],
        files: vec![PlannedFile::new(
            "opencode.json",
            path,
            current,
            restored,
            None,
        )],
        ..Default::default()
    })
}

fn restore_doc(doc: &mut Value, official: Option<&Value>) {
    let Some(root) = doc.as_object_mut() else {
        return;
    };
    if root.get("model").and_then(Value::as_str) == Some(AGENTGATE_MODEL) {
        match official.and_then(|o| o.get("model")) {
            Some(original) => root.insert("model".into(), original.clone()),
            None => root.remove("model"),
        };
    }
    let official_options = official.and_then(|o| o.pointer("/provider/openai/options"));
    let openai = object_entry(object_entry(root, "provider"), "openai");
    let models = object_entry(openai, "models");
    match official.and_then(|o| o.pointer("/provider/openai/models")?.get(MODEL_ID)) {
        Some(original) => models.insert(MODEL_ID.into(), original.clone()),
        None => models.remove(MODEL_ID),
    };
    let options = object_entry(openai, "options");
    for key in ["apiKey", "baseURL"] {
        match official_options.and_then(|o| o.get(key)) {
            Some(original) => options.insert(key.into(), original.clone()),
            None => options.remove(key),
        };
    }
    // 由内到外清掉接入时新建、现在空了的对象。
    for depth in [
        "/provider/openai/models",
        "/provider/openai/options",
        "/provider/openai",
        "/provider",
    ] {
        let is_empty = doc
            .pointer(depth)
            .and_then(Value::as_object)
            .is_some_and(|o| o.is_empty());
        if !is_empty || official.is_some_and(|o| o.pointer(depth).is_some()) {
            continue;
        }
        let (parent, key) = depth.rsplit_once('/').unwrap_or(("", depth));
        if let Some(parent) = doc.pointer_mut(parent).and_then(Value::as_object_mut) {
            parent.remove(key);
        }
    }
}

/// 内置 openai provider 被改成了网关地址;默认模型属于 openai/ 时请求才会走它。
pub fn read_connection() -> Result<ConnectionOnDisk, ConfigReadFailure> {
    const FILE: &str = "opencode.json";
    const OPTIONS: [&str; 3] = ["provider", "openai", "options"];
    let doc = cc::read_document(&config_path()?)?;
    let option =
        |key: &str| cc::string_at(doc.as_ref(), &[OPTIONS[0], OPTIONS[1], OPTIONS[2], key]);
    let model = cc::string_at(doc.as_ref(), &["model"]);
    let is_declared = doc
        .as_ref()
        .and_then(|d| d.pointer("/provider/openai/models")?.get(MODEL_ID))
        .is_some();
    // 旧版接入没写模型声明,OpenCode 一个请求都发不出来,要提示重新配置。
    let selection = if model.as_deref() == Some(AGENTGATE_MODEL) && !is_declared {
        Selection {
            is_selected: false,
            current: ConfigValue::new(FILE, format!("provider.openai.models.{MODEL_ID}"), None),
            expected: "MuxLayer".into(),
        }
    } else {
        Selection {
            is_selected: model.as_deref().is_some_and(|m| m.starts_with("openai/")),
            current: ConfigValue::new(FILE, "model", model.clone()),
            expected: AGENTGATE_MODEL.into(),
        }
    };
    Ok(ConnectionOnDisk {
        is_dedicated_slot: false,
        base_url: ConfigValue::new(FILE, "provider.openai.options.baseURL", option("baseURL")),
        url_path: "/v1",
        token: ConfigValue::new(FILE, "provider.openai.options.apiKey", option("apiKey")),
        selection: Some(selection),
        model: model.map(|m| m.strip_prefix("openai/").unwrap_or(&m).to_string()),
    })
}

pub fn open_config() -> Result<(), AppError> {
    let path = config_path()?;
    if !path.exists() {
        return Err(AppError::new(
            codes::OPENCODE_CONFIG_NOT_FOUND,
            "OpenCode config file does not exist",
        ));
    }
    open::that(&path).map_err(|e| {
        AppError::new(
            codes::OPENCODE_CONFIG_OPEN_FAILED,
            format!("Failed to open: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};

    fn cp() -> PathBuf {
        config_path().unwrap()
    }

    #[test]
    fn apply_upserts_only_openai_options_and_keeps_other_providers() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(cp().parent().unwrap()).unwrap();
        std::fs::write(
            cp(),
            r#"{"provider":{"anthropic":{"options":{"apiKey":"sk-ant"}},"ollama":{"npm":"@ai-sdk/openai-compatible","options":{"baseURL":"http://localhost:11434/v1"}},"openai":{"models":{"gpt-x":{}},"options":{"timeout":600000,"apiKey":"sk-openai"}}}}"#,
        )
        .unwrap();
        apply("127.0.0.1", 9090).unwrap();
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(cp()).unwrap()).unwrap();
        assert_eq!(doc["provider"]["anthropic"]["options"]["apiKey"], "sk-ant");
        assert_eq!(
            doc["provider"]["ollama"]["options"]["baseURL"],
            "http://localhost:11434/v1"
        );
        assert!(doc["provider"]["openai"]["models"].get("gpt-x").is_some());
        assert_eq!(doc["provider"]["openai"]["options"]["timeout"], 600000);
        assert!(doc["provider"]["openai"]["options"]["apiKey"]
            .as_str()
            .unwrap()
            .starts_with("ag_local_"));
        assert_eq!(
            doc["provider"]["openai"]["options"]["baseURL"],
            "http://127.0.0.1:9090/v1"
        );
        cleanup(&temp);
    }

    /// OpenCode 只认自己模型表里或配置里声明过的模型,没声明就报 Model not found,一个请求都不发。
    #[test]
    fn connecting_declares_the_model_and_switching_back_removes_it() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply("127.0.0.1", 9090).unwrap();
        let read =
            || -> Value { serde_json::from_str(&std::fs::read_to_string(cp()).unwrap()).unwrap() };
        let declared = "/provider/openai/models/muxlayer";
        assert!(read().pointer(declared).is_some());
        assert!(read_connection().unwrap().selection.unwrap().is_selected);

        plan_switch_to_official(None)
            .unwrap()
            .commit(codes::OPENCODE_RESTORE_FAILED)
            .unwrap();
        assert_eq!(read(), serde_json::json!({}));
        cleanup(&temp);
    }

    #[test]
    fn config_written_by_older_versions_is_reported_as_not_usable() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply("127.0.0.1", 9090).unwrap();
        let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(cp()).unwrap()).unwrap();
        doc["provider"]["openai"]
            .as_object_mut()
            .unwrap()
            .remove("models");
        std::fs::write(cp(), doc.to_string()).unwrap();
        let selection = read_connection().unwrap().selection.unwrap();
        assert!(!selection.is_selected);
        assert_eq!(selection.current.key, "provider.openai.models.muxlayer");
        cleanup(&temp);
    }

    #[test]
    fn detect_ignores_decoy_mcp_name() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(cp().parent().unwrap()).unwrap();
        std::fs::write(
            cp(),
            r#"{"mcp":{"muxlayer-docs":{"type":"local","command":["agentgate"]}},"model":"anthropic/claude"}"#,
        )
        .unwrap();
        assert!(!detect().has_agentgate);
        cleanup(&temp);
    }

    #[cfg(unix)]
    #[test]
    fn apply_writes_owner_only_and_refuses_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        apply("127.0.0.1", 9090).unwrap();
        let mode = std::fs::metadata(cp()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let bad: &[u8] = b"{\"provider\":{}} \xff";
        std::fs::write(cp(), bad).unwrap();
        assert!(apply("127.0.0.1", 9090).is_err());
        assert_eq!(std::fs::read(cp()).unwrap(), bad);
        cleanup(&temp);
    }

    #[test]
    fn test_detect_no_config() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let status = detect();
        assert!(!status.exists);
        assert!(!status.has_agentgate);
        cleanup(&temp);
    }

    #[test]
    fn test_apply_creates_config() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let result = apply("127.0.0.1", 9090).unwrap();
        assert!(result.success);
        assert!(config_path().unwrap().exists());
        let content = std::fs::read_to_string(config_path().unwrap()).unwrap();
        assert!(content.contains("ag_local_"));
        assert!(content.contains("127.0.0.1:9090"));
        assert!(content.contains("openai/muxlayer"));
        cleanup(&temp);
    }

    #[test]
    fn test_apply_preserves_existing_fields() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        std::fs::create_dir_all(config_path().unwrap().parent().unwrap()).unwrap();
        std::fs::write(
            config_path().unwrap(),
            r#"{"autoupdate":true,"tools":{"bash":true}}"#,
        )
        .unwrap();
        let result = apply("127.0.0.1", 9090).unwrap();
        assert!(result.success);
        let content = std::fs::read_to_string(config_path().unwrap()).unwrap();
        assert!(content.contains("autoupdate"));
        assert!(content.contains("ag_local_"));
        cleanup(&temp);
    }
}
