//! 改客户端配置的唯一入口:接入、切回官方、恢复历史。
//!
//! 固定顺序:算出计划 → 给用户预览 → 用户确认后重新计算并比对指纹 → 备份当前状态 →
//! 写入,失败恢复。每次写入前都存了当前状态,所以切回官方和恢复本身也能再撤销。

use serde::{Deserialize, Serialize};

use crate::errors::{codes, AppError};
use crate::storage::apply_history::{self, ClientSnapshot, SnapshotFile};
use crate::storage::db::DbPool;
use crate::storage::recommended_mappings::{supplement_active_provider, MappingProfile};
use crate::tools::client_connection::GatewayTarget;
use crate::tools::client_files as cf;
use crate::tools::client_registry::{ClientId, ConnectOptions};
use crate::tools::config_plan::{ChangePlan, FileChangePreview, PlannedFile};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClientChangeRequest {
    /// 接入,或在地址 / 令牌变了之后重新配置。
    Connect {
        client: ClientId,
        /// 仅 Codex:沿用旧版的 deepseek 供应商 id,让旧会话还能继续。`None` = 保持现状。
        #[serde(default)]
        legacy_deepseek: Option<bool>,
    },
    SwitchToOfficial {
        client: ClientId,
    },
    /// 恢复到某条历史记录保存的状态。
    Restore {
        history_id: String,
    },
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientChangePreview {
    /// 历史记录里的 client_id(全局指令与 MCP 也有自己的 id)。
    pub client_id: String,
    pub files: Vec<FileChangePreview>,
    pub warnings: Vec<String>,
    /// false:目标状态与现状相同,执行也不会写任何文件。
    pub has_changes: bool,
    /// 执行时原样传回;期间任何相关文件被改过都会被拒绝。
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientChangeResult {
    pub client_id: String,
    pub has_changes: bool,
    /// 改动前状态的历史记录,恢复它即可撤销本次改动;没有改动时为空。
    pub undo_history_id: Option<String>,
    pub files: Vec<FileChangePreview>,
    pub warnings: Vec<String>,
}

struct PreparedChange {
    client_id: String,
    action: &'static str,
    summary: String,
    plan: ChangePlan,
    error_code: &'static str,
}

pub fn preview(
    db: &DbPool,
    request: &ClientChangeRequest,
) -> Result<ClientChangePreview, AppError> {
    let _config_lock = crate::fsutil::lock_client_configs();
    let prepared = prepare(db, request)?;
    Ok(ClientChangePreview {
        client_id: prepared.client_id,
        files: prepared.plan.preview_files(),
        has_changes: prepared.plan.has_changes(),
        fingerprint: prepared.plan.fingerprint(),
        warnings: prepared.plan.warnings,
    })
}

pub fn execute(
    db: &DbPool,
    request: &ClientChangeRequest,
    expected_fingerprint: &str,
) -> Result<ClientChangeResult, AppError> {
    run(db, request, Some(expected_fingerprint))
}

/// 旧的「一键回滚」入口没有预览步骤,不比对指纹,其余流程相同。
pub fn restore_without_preview(db: &DbPool, history_id: &str) -> Result<(), AppError> {
    let request = ClientChangeRequest::Restore {
        history_id: history_id.to_string(),
    };
    run(db, &request, None).map(|_| ())
}

fn run(
    db: &DbPool,
    request: &ClientChangeRequest,
    expected_fingerprint: Option<&str>,
) -> Result<ClientChangeResult, AppError> {
    let _config_lock = crate::fsutil::lock_client_configs();
    let prepared = prepare(db, request)?;
    let plan = &prepared.plan;
    if expected_fingerprint.is_some_and(|expected| expected != plan.fingerprint()) {
        return Err(AppError::new(
            codes::CLIENT_CONFIG_CHANGED,
            "The configuration changed after the preview, so nothing was written",
        )
        .with_suggestion("Preview the change again and retry"));
    }
    let mut undo_history_id = None;
    if plan.has_changes() {
        let (_, history_id) = with_snapshot_backup(
            db,
            &prepared.client_id,
            prepared.action,
            &snapshot_of(plan),
            &prepared.summary,
            || {
                prepare_directories(request)?;
                plan.commit(prepared.error_code)
            },
        )?;
        undo_history_id = Some(history_id);
    }
    supplement_mappings(db, request);
    Ok(ClientChangeResult {
        client_id: prepared.client_id,
        has_changes: plan.has_changes(),
        undo_history_id,
        files: plan.preview_files(),
        warnings: prepared.plan.warnings,
    })
}

/// 备份用计划里读到的内容,不重读磁盘:写入前还会核对磁盘与它一致。
fn snapshot_of(plan: &ChangePlan) -> ClientSnapshot {
    ClientSnapshot {
        files: plan.files.iter().map(SnapshotFile::from_planned).collect(),
    }
}

impl SnapshotFile {
    pub(crate) fn from_planned(file: &PlannedFile) -> Self {
        let section = file.backup_section.as_ref();
        Self {
            name: file.name.clone(),
            absolute_path: file.path.to_string_lossy().to_string(),
            existed: file.before.is_some(),
            content: section
                .or(file.before.as_ref())
                .cloned()
                .unwrap_or_default(),
            content_omitted: false,
            section: section.map(|_| crate::tools::mcp_change::MCP_SECTION.to_string()),
        }
    }
}

fn prepare_directories(request: &ClientChangeRequest) -> Result<(), AppError> {
    match request {
        ClientChangeRequest::Connect {
            client: ClientId::DeepseekHarness,
            ..
        } => crate::tools::deepseek_harness::restrict_data_dir(),
        _ => Ok(()),
    }
}

/// 为当前供应商补全推荐的模型映射。接入已经完成,补全失败只影响个别模型名,不算失败。
fn supplement_mappings(db: &DbPool, request: &ClientChangeRequest) {
    let profile = match request {
        ClientChangeRequest::Connect { client, .. } => match client {
            ClientId::Codex => MappingProfile::Codex,
            ClientId::ClaudeCode => MappingProfile::ClaudeCode,
            _ => return,
        },
        _ => return,
    };
    let result = db
        .get()
        .map_err(|e| AppError::internal(format!("DB pool unavailable: {e}")))
        .and_then(|conn| supplement_active_provider(&conn, profile));
    if let Err(error) = result {
        tracing::warn!(%error, "failed to supplement model mappings");
    }
}

fn prepare(db: &DbPool, request: &ClientChangeRequest) -> Result<PreparedChange, AppError> {
    let conn = db
        .get()
        .map_err(|e| AppError::internal(format!("DB pool unavailable: {e}")))?;
    match request {
        ClientChangeRequest::Connect {
            client,
            legacy_deepseek,
        } => {
            let settings = crate::storage::gateway_settings::get(&conn)?;
            let provider = settings
                .active_provider_id
                .as_deref()
                .and_then(|id| crate::storage::providers::get_by_id(&conn, id).ok());
            let options = ConnectOptions {
                active_provider_type: provider.as_ref().map(|p| p.provider_type.clone()),
                default_model: provider
                    .map_or_else(|| "gpt-5.5".to_string(), |provider| provider.default_model),
                legacy_deepseek: *legacy_deepseek,
            };
            let token = cf::gateway_token(client.display_name(), client.token_error_code())?;
            let target = GatewayTarget::new(&settings.host, settings.port, &token);
            Ok(PreparedChange {
                client_id: client.as_str().to_string(),
                action: "apply",
                summary: "apply".to_string(),
                plan: client
                    .plan_connect(&target, &options)?
                    .without_cosmetic_changes(),
                error_code: client.write_error_code(),
            })
        }
        ClientChangeRequest::SwitchToOfficial { client } => {
            let initial = apply_history::initial(&conn, client.as_str())?
                .map(|entry| parse_snapshot(&entry.snapshot_json))
                .transpose()?;
            Ok(PreparedChange {
                client_id: client.as_str().to_string(),
                action: "disable",
                summary: "switch to official".to_string(),
                plan: client.plan_switch_to_official(initial.as_ref())?,
                error_code: client.restore_error_code(),
            })
        }
        ClientChangeRequest::Restore { history_id } => {
            let entry = apply_history::get(&conn, history_id)?;
            Ok(PreparedChange {
                plan: plan_restore(&entry.client_id, &parse_snapshot(&entry.snapshot_json)?)?,
                client_id: entry.client_id,
                action: "restore",
                summary: format!("restore {}", entry.created_at),
                error_code: codes::CLIENT_RESTORE_FAILED,
            })
        }
    }
}

fn parse_snapshot(json: &str) -> Result<ClientSnapshot, AppError> {
    serde_json::from_str(json)
        .map_err(|e| AppError::internal(format!("snapshot deserialise failed: {e}")))
}

/// 恢复计划:逐字节写回快照内容,快照时不存在的文件删除。任何文件在快照时读不出
/// (`content_omitted`)就整体拒绝。
fn plan_restore(client_id: &str, snapshot: &ClientSnapshot) -> Result<ChangePlan, AppError> {
    let code = codes::CLIENT_RESTORE_FAILED;
    let mut plan = ChangePlan::default();
    for file in &snapshot.files {
        if file.content_omitted {
            return Err(AppError::new(
                code,
                format!("{} 在快照时无法读取,内容未保存,不能回滚到该记录", file.name),
            ));
        }
        if file.section.is_some() {
            plan.files
                .push(crate::tools::mcp_change::plan_restore(client_id, file)?);
            continue;
        }
        let path = std::path::PathBuf::from(&file.absolute_path);
        let before = cf::read_optional(&path, code)?;
        // 已有文件保留原权限;重新建出来的可能含密钥,只给本人读写。
        let mode = before.is_none().then_some(cf::SECRET_FILE_MODE);
        plan.files.push(PlannedFile::new(
            &file.name,
            path,
            before,
            file.existed.then(|| file.content.clone()),
            mode,
        ));
    }
    Ok(plan)
}

/// 先把客户端当前的配置存进 `client_apply_history`,再执行 `change`。
///
/// 存不下来就不动用户的文件:没有退路的改动不做。`change` 失败时删掉这条记录 —— 什么
/// 都没变,不该在历史里留一条「改过」。全程持有客户端配置锁,快照与写入之间不会插进
/// 别的命令。
pub(crate) fn with_config_backup<T>(
    db: &DbPool,
    client_id: &str,
    action: &str,
    paths: Vec<(&'static str, std::path::PathBuf)>,
    summary: &str,
    change: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _config_lock = crate::fsutil::lock_client_configs();
    let snapshot = apply_history::snapshot_files_at(&paths);
    with_snapshot_backup(db, client_id, action, &snapshot, summary, change).map(|(value, _)| value)
}

/// 同上,快照由调用方给出;返回 `change` 的结果和历史记录 id。
pub(crate) fn with_snapshot_backup<T>(
    db: &DbPool,
    client_id: &str,
    action: &str,
    snapshot: &ClientSnapshot,
    summary: &str,
    change: impl FnOnce() -> Result<T, AppError>,
) -> Result<(T, String), AppError> {
    let backup_failed = |reason: String| {
        AppError::new(
            crate::errors::codes::CLIENT_BACKUP_FAILED,
            "The current configuration could not be backed up, so nothing was changed",
        )
        .with_detail(reason)
    };
    if let Some(file) = snapshot.files.iter().find(|file| file.content_omitted) {
        return Err(backup_failed(format!("Cannot read {}", file.absolute_path)));
    }
    let connection = || {
        db.get()
            .map_err(|e| AppError::internal(format!("DB pool unavailable: {e}")))
    };
    // 连接用完即还:`change` 自己也可能要用数据库。
    let history_id = connection()
        .and_then(|conn| apply_history::insert(&conn, client_id, action, snapshot, summary))
        .map_err(|e| backup_failed(e.to_string()))?;
    match change() {
        Ok(value) => {
            if let Err(e) = connection().and_then(|conn| apply_history::trim_old(&conn, client_id))
            {
                tracing::warn!(client_id, error = %e, "failed to trim client apply history");
            }
            Ok((value, history_id))
        }
        Err(error) => {
            if let Err(e) = connection().and_then(|conn| apply_history::discard(&conn, &history_id))
            {
                tracing::warn!(client_id, error = %e, "failed to discard unused history entry");
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use r2d2::Pool;
    use r2d2_sqlite::SqliteConnectionManager;

    use super::*;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};
    use crate::tools::client_registry::ALL;

    fn database() -> DbPool {
        let pool = Pool::builder()
            .max_size(1)
            .build(SqliteConnectionManager::memory())
            .unwrap();
        crate::storage::migrations::run_migrations(&pool.get().unwrap()).unwrap();
        pool
    }

    fn connect(client: ClientId) -> ClientChangeRequest {
        ClientChangeRequest::Connect {
            client,
            legacy_deepseek: None,
        }
    }

    fn confirm(db: &DbPool, request: &ClientChangeRequest) -> ClientChangeResult {
        let preview = preview(db, request).unwrap();
        execute(db, request, &preview.fingerprint).unwrap()
    }

    fn contents(client: ClientId) -> Vec<Option<String>> {
        client
            .config_paths()
            .into_iter()
            .map(|(_, path)| std::fs::read_to_string(path).ok())
            .collect()
    }

    /// 用户已有的配置样例:(文件名, 内容)。
    fn existing_config(client: ClientId) -> Vec<(&'static str, &'static str)> {
        match client {
            ClientId::ClaudeCode => vec![(
                "settings.json",
                "{\n  \"theme\": \"dark\",\n  \"env\": {\n    \"ANTHROPIC_AUTH_TOKEN\": \"corp\"\n  }\n}",
            )],
            ClientId::ClaudeDesktop => vec![(
                "meta",
                "{\n  \"appliedId\": \"mine\",\n  \"entries\": [\n    {\n      \"id\": \"mine\",\n      \"name\": \"Mine\"\n    }\n  ]\n}",
            )],
            ClientId::Codex => vec![(
                "config.toml",
                "model_provider = \"corp\"\n\n[model_providers.corp]\nbase_url = \"https://corp.example\"\n",
            )],
            ClientId::OpenCode => vec![(
                "opencode.json",
                "{\n  \"theme\": \"x\",\n  \"model\": \"anthropic/claude\"\n}\n",
            )],
            ClientId::AtomCode => vec![(
                "config.toml",
                "default_provider = \"kimi\"\n\n[providers.kimi]\napi_key = \"k\"\n",
            )],
            ClientId::Gemini => vec![
                ("settings.json", "{\n  \"theme\": \"x\"\n}\n"),
                (".env", "GOOGLE_CLOUD_PROJECT=p\n"),
            ],
            ClientId::KimiCli | ClientId::CodeLeveler => vec![(
                "config.toml",
                "default_model = \"own\"\n\n[models.own]\nprovider = \"own\"\n",
            )],
            ClientId::GrokBuild => vec![(
                "config.toml",
                "[models]\ndefault = \"own\"\n\n[model.own]\nmodel = \"grok\"\n",
            )],
            ClientId::DeepseekHarness => vec![(
                "settings.yaml",
                "theme: x\nagent-default-model:\n  provider: own\n  model: m\n",
            )],
        }
    }

    fn write_existing(client: ClientId) {
        let paths = client.config_paths();
        for (name, content) in existing_config(client) {
            let (_, path) = paths.iter().find(|(n, _)| *n == name).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    fn testable() -> impl Iterator<Item = ClientId> {
        ALL.into_iter()
            .filter(|c| *c != ClientId::ClaudeDesktop || cfg!(target_os = "macos"))
    }

    /// 对每个客户端:接入 → 切回官方保留用户内容 → 撤销切回 → 撤销接入得到原文件。
    #[test]
    fn every_change_previews_then_applies_and_can_be_undone() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for client in testable() {
            let temp = setup_temp_home();
            let db = database();
            write_existing(client);
            let original = contents(client);

            let request = connect(client);
            let shown = preview(&db, &request).unwrap();
            assert_eq!(contents(client), original, "{client:?} 预览不写文件");
            assert!(shown.has_changes);
            let text = serde_json::to_string(&shown).unwrap();
            let token = crate::security::local_token::read_token().unwrap();
            assert!(!text.contains(&token), "{client:?} 预览泄漏令牌");
            assert!(
                shown
                    .files
                    .iter()
                    .any(|f| f.keys.iter().any(|k| k.is_secret)),
                "{client:?}"
            );

            let connected = execute(&db, &request, &shown.fingerprint).unwrap();
            let connected_contents = contents(client);
            assert_ne!(connected_contents, original);

            let official = confirm(&db, &ClientChangeRequest::SwitchToOfficial { client });
            // JSON 重新序列化会改键顺序,按内容比较;其它格式逐字比较。
            let content = |text: &str| match serde_json::from_str::<serde_json::Value>(text) {
                Ok(value) => value.to_string(),
                Err(_) => text.trim().to_string(),
            };
            for (now, before) in contents(client).iter().zip(&original) {
                let now = now.as_deref().unwrap_or_default();
                match before {
                    Some(before) => assert_eq!(content(now), content(before), "{client:?}"),
                    None => assert!(!now.contains("ag_local_"), "{client:?} {now}"),
                }
            }

            let undo = |id: Option<String>| ClientChangeRequest::Restore {
                history_id: id.unwrap(),
            };
            confirm(&db, &undo(official.undo_history_id));
            assert_eq!(contents(client), connected_contents, "{client:?} 撤销切回");
            let restored = confirm(&db, &undo(connected.undo_history_id));
            assert_eq!(contents(client), original, "{client:?} 撤销接入");
            confirm(&db, &undo(restored.undo_history_id));
            assert_eq!(contents(client), connected_contents, "{client:?} 撤销恢复");
            cleanup(&temp);
        }
    }

    #[test]
    fn execute_is_refused_when_the_file_changed_after_preview() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for client in testable() {
            let temp = setup_temp_home();
            let db = database();
            write_existing(client);
            let request = connect(client);
            let shown = preview(&db, &request).unwrap();
            let (name, content) = existing_config(client)[0];
            let (_, path) = client
                .config_paths()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap();
            let edited = format!("{content}\n");
            std::fs::write(&path, &edited).unwrap();
            let err = execute(&db, &request, &shown.fingerprint).unwrap_err();
            assert_eq!(err.code, codes::CLIENT_CONFIG_CHANGED, "{client:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
            let conn = db.get().unwrap();
            assert!(apply_history::list(&conn, client.as_str())
                .unwrap()
                .is_empty());
            cleanup(&temp);
        }
    }

    #[test]
    fn connecting_again_without_differences_changes_nothing() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for client in testable() {
            let temp = setup_temp_home();
            let db = database();
            write_existing(client);
            confirm(&db, &connect(client));
            let again = confirm(&db, &connect(client));
            assert!(!again.has_changes, "{client:?} {:?}", again.files);
            assert!(again.undo_history_id.is_none());
            cleanup(&temp);
        }
    }

    /// 每个客户端报自己的错误码和名字,而不是都说 Codex。
    #[test]
    fn missing_gateway_token_is_reported_per_client() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = std::collections::HashSet::new();
        for client in testable() {
            let temp = setup_temp_home();
            write_existing(client);
            // 令牌文件的位置被一个目录占住:既读不出也写不进。
            std::fs::create_dir_all(crate::security::local_token::token_path()).unwrap();
            let err = preview(&database(), &connect(client)).unwrap_err();
            assert_eq!(err.code, client.token_error_code());
            assert!(err.message.contains(client.display_name()), "{err:?}");
            assert!(seen.insert(err.code));
            cleanup(&temp);
        }
    }

    // ── 恢复语义(原 apply_history::restore_files 的用例)──

    fn restore(snapshot: &ClientSnapshot) -> Result<(), AppError> {
        plan_restore("codex", snapshot)?.commit(codes::CLIENT_RESTORE_FAILED)
    }

    /// 回归:快照脱敏后回滚会把 gateway token 当成原 key 写回、丢掉
    /// ANTHROPIC_AUTH_TOKEN、把 Codex auth.json 的 tokens 删光(需重新登录)。
    /// 回滚必须逐字节恢复 apply 之前的文件。
    #[test]
    fn rollback_after_key_replacing_apply_restores_original_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let cases: [(&'static str, &str, &str); 3] = [
            (
                "settings.json",
                "{\n  \"env\": {\n    \"ANTHROPIC_BASE_URL\": \"https://corp.example\",\n    \"ANTHROPIC_AUTH_TOKEN\": \"corp-token\",\n    \"ANTHROPIC_API_KEY\": \"sk-ant-orig\"\n  }\n}\n",
                "{\n  \"env\": {\n    \"ANTHROPIC_BASE_URL\": \"http://127.0.0.1:9090\",\n    \"ANTHROPIC_API_KEY\": \"ag_local_gw\"\n  }\n}\n",
            ),
            (
                "auth.json",
                r#"{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{"id_token":"eyJ.id","access_token":"eyJ.at","refresh_token":"rt-orig","account_id":"acct-1"},"last_refresh":"2026-01-01T00:00:00Z"}"#,
                r#"{"OPENAI_API_KEY":"ag_local_gw"}"#,
            ),
            (
                "config.toml",
                "model_provider = \"corp\"\n[model_providers.corp]\nbase_url = \"https://corp\"\nenv_key = \"CORP_API_KEY\"\n",
                "model_provider = \"OpenAI\"\n[model_providers.OpenAI]\nexperimental_bearer_token = \"ag_local_gw\"\n",
            ),
        ];
        for (name, original, applied) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, original).unwrap();
            let snap = apply_history::snapshot_files_at(&[(name, path.clone())]);
            std::fs::write(&path, applied).unwrap();
            restore(&snap).unwrap();
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                original,
                "{name} must be restored byte-for-byte"
            );
        }
    }

    #[test]
    fn rollback_removes_file_that_did_not_exist_at_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".env");
        let snap = apply_history::snapshot_files_at(&[(".env", path.clone())]);
        std::fs::write(&path, "GEMINI_API_KEY=ag_local_gw\n").unwrap();
        restore(&snap).unwrap();
        assert!(!path.exists());
    }

    /// 快照时文件存在但读不出(非 UTF-8 / 权限):不能记成「不存在」,否则回滚会删掉它。
    #[test]
    fn rollback_refuses_snapshot_of_unreadable_file_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("config.toml");
        std::fs::write(&bad, b"a = 1 \xff").unwrap();
        let ok = dir.path().join("auth.json");
        std::fs::write(&ok, "{}").unwrap();
        let snap = apply_history::snapshot_files_at(&[
            ("auth.json", ok.clone()),
            ("config.toml", bad.clone()),
        ]);
        std::fs::write(&ok, "{\"changed\":1}").unwrap();
        assert!(restore(&snap).is_err());
        assert_eq!(std::fs::read(&bad).unwrap(), b"a = 1 \xff");
        assert_eq!(std::fs::read_to_string(&ok).unwrap(), "{\"changed\":1}");
    }
}
