use rusqlite::{params, Connection};

use crate::errors::AppError;
use crate::models::provider::{
    split_api_keys, CreateProviderInput, Provider, ProviderClearField, ProviderView,
    UpdateProviderInput, VerificationRecord,
};
use crate::models::route_profile::RoutePrimaryReplacement;

const PROVIDER_COLUMNS: &str = "id, name, provider_type, base_url, api_key, default_model, reasoning_model, supported_models, model_mapping, extra_headers, anthropic_base_url, responses_base_url, \
                                 protocol, timeout_seconds, status, supports_vision, auto_cache_control, supports_cache, model_capabilities, provider_quirks, body_filter_enabled, thinking_rectifier_enabled, error_mapper_enabled, model_degradation_chain, model_context_windows, enabled, is_active, created_at, updated_at";

fn map_provider_row(row: &rusqlite::Row) -> rusqlite::Result<Provider> {
    Ok(Provider {
        id: row.get(0)?,
        name: row.get(1)?,
        provider_type: row.get(2)?,
        base_url: row.get(3)?,
        api_key: row.get(4)?,
        default_model: row.get(5)?,
        reasoning_model: row.get(6)?,
        supported_models: row.get(7)?,
        model_mapping: row.get(8)?,
        extra_headers: row.get(9)?,
        anthropic_base_url: row.get(10)?,
        responses_base_url: row.get(11)?,
        protocol: row.get(12)?,
        timeout_seconds: row.get(13)?,
        status: row.get(14)?,
        supports_vision: row.get(15)?,
        auto_cache_control: row.get(16)?,
        supports_cache: row.get(17)?,
        model_capabilities: row.get(18)?,
        provider_quirks: row.get(19)?,
        body_filter_enabled: row.get(20)?,
        thinking_rectifier_enabled: row.get(21)?,
        error_mapper_enabled: row.get(22)?,
        model_degradation_chain: row.get(23)?,
        model_context_windows: row.get(24)?,
        enabled: row.get(25)?,
        is_active: row.get(26)?,
        created_at: row.get(27)?,
        updated_at: row.get(28)?,
    })
}

pub fn list_all(conn: &Connection) -> Result<Vec<Provider>, AppError> {
    let sql =
        format!("SELECT {PROVIDER_COLUMNS} FROM providers ORDER BY is_active DESC, created_at ASC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_provider_row)?;
    let mut providers = Vec::new();
    for row in rows {
        providers.push(row?);
    }
    Ok(providers)
}

pub fn get_by_id(conn: &Connection, id: &str) -> Result<Provider, AppError> {
    let sql = format!("SELECT {PROVIDER_COLUMNS} FROM providers WHERE id = ?1");
    conn.query_row(&sql, [id], map_provider_row)
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::not_found("Provider", id),
            other => AppError::database(other),
        })
}

pub fn create(conn: &Connection, mut input: CreateProviderInput) -> Result<Provider, AppError> {
    crate::storage::provider_endpoints::apply_to_create_input(&mut input);
    crate::storage::recommended_mappings::apply_to_create_input(&mut input);

    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let timeout = input.timeout_seconds.unwrap_or(120);
    let enabled = input.enabled.unwrap_or(true);
    let provider_quirks = with_api_key_requirement(
        input.provider_quirks,
        input.requires_api_key.unwrap_or(true),
    )?;

    conn.execute(
        "INSERT INTO providers (id, name, provider_type, base_url, api_key, default_model, reasoning_model,
                                supported_models, model_mapping, extra_headers, anthropic_base_url, responses_base_url, protocol, timeout_seconds, status, auto_cache_control, model_capabilities,
                                provider_quirks, body_filter_enabled, thinking_rectifier_enabled, error_mapper_enabled, model_degradation_chain, model_context_windows,
                                enabled, is_active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'not_tested', ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, 0, ?24, ?24)",
        params![
            &id,
            &input.name,
            &input.provider_type,
            &input.base_url,
            &input.api_key,
            &input.default_model,
            &input.reasoning_model,
            &input.supported_models,
            &input.model_mapping,
            &input.extra_headers,
            &input.anthropic_base_url,
            &input.responses_base_url,
            &input.protocol,
            timeout,
            &input.auto_cache_control,
            &input.model_capabilities,
            &provider_quirks,
            &input.body_filter_enabled,
            &input.thinking_rectifier_enabled,
            &input.error_mapper_enabled,
            &input.model_degradation_chain,
            &input.model_context_windows,
            enabled,
            &now,
        ],
    )?;

    get_by_id(conn, &id)
}

pub fn update(
    conn: &Connection,
    id: &str,
    mut input: UpdateProviderInput,
) -> Result<Provider, AppError> {
    reject_set_and_clear(&input)?;
    // 端点的清空要先落到 input 上,协议列表才会跟着调整。
    for field in &input.clear_fields {
        match field {
            ProviderClearField::AnthropicBaseUrl => input.anthropic_base_url = Some(String::new()),
            ProviderClearField::ResponsesBaseUrl => input.responses_base_url = Some(String::new()),
            _ => {}
        }
    }
    let existing = get_by_id(conn, id)?;
    let now = chrono::Utc::now().to_rfc3339();

    let effective_provider_type = input
        .provider_type
        .as_deref()
        .unwrap_or(&existing.provider_type)
        .to_string();
    let type_changed = effective_provider_type != existing.provider_type;
    let effective_api_key = input
        .api_key
        .as_deref()
        .or(existing.api_key.as_deref())
        .map(str::to_string);
    crate::storage::provider_endpoints::apply_to_update_input(
        &effective_provider_type,
        effective_api_key.as_deref(),
        &existing.base_url,
        existing.anthropic_base_url.as_deref(),
        &existing.protocol,
        existing.responses_base_url.as_deref(),
        &mut input,
    );

    let cleared = input.clear_fields;
    let pick = |field: ProviderClearField, new: Option<String>, old: Option<String>| {
        resolve_text(cleared.contains(&field), new, old)
    };
    let endpoint = |new: Option<String>, old: Option<String>| {
        resolve_text(false, new, if type_changed { None } else { old })
    };

    let name = input.name.unwrap_or_else(|| existing.name.clone());
    let provider_type = input
        .provider_type
        .unwrap_or_else(|| existing.provider_type.clone());
    let base_url = input.base_url.unwrap_or_else(|| existing.base_url.clone());
    let api_key = pick(
        ProviderClearField::ApiKey,
        input.api_key,
        existing.api_key.clone(),
    );
    let default_model = input
        .default_model
        .unwrap_or_else(|| existing.default_model.clone());
    let reasoning_model = pick(
        ProviderClearField::ReasoningModel,
        input.reasoning_model,
        existing.reasoning_model.clone(),
    );
    let supported_models = pick(
        ProviderClearField::SupportedModels,
        input.supported_models,
        existing.supported_models.clone(),
    );
    // 明确清空映射存 "{}" 而不是 NULL:NULL 表示「从没配过」,后续会自动补推荐映射,
    // 用户清空的就又回来了。
    let model_mapping = if cleared.contains(&ProviderClearField::ModelMapping) {
        Some("{}".to_string())
    } else {
        input
            .model_mapping
            .or_else(|| existing.model_mapping.clone())
    };
    let extra_headers = pick(
        ProviderClearField::ExtraHeaders,
        input.extra_headers,
        existing.extra_headers.clone(),
    );
    let anthropic_base_url = endpoint(
        input.anthropic_base_url,
        existing.anthropic_base_url.clone(),
    );
    let responses_base_url = endpoint(
        input.responses_base_url,
        existing.responses_base_url.clone(),
    );
    let protocol = input.protocol.unwrap_or_else(|| existing.protocol.clone());
    let timeout_seconds = input.timeout_seconds.unwrap_or(existing.timeout_seconds);
    let auto_cache_control = if cleared.contains(&ProviderClearField::AutoCacheControl) {
        None
    } else {
        input.auto_cache_control.or(existing.auto_cache_control)
    };
    let model_capabilities = pick(
        ProviderClearField::ModelCapabilities,
        input.model_capabilities,
        existing.model_capabilities.clone(),
    );
    let requires_api_key = input
        .requires_api_key
        .unwrap_or_else(|| existing.requires_api_key());
    let provider_quirks = with_api_key_requirement(
        pick(
            ProviderClearField::ProviderQuirks,
            input.provider_quirks,
            existing.provider_quirks.clone(),
        ),
        requires_api_key,
    )?;
    let switch = |field: ProviderClearField, new: Option<i64>, old: Option<i64>| {
        if cleared.contains(&field) {
            None
        } else {
            new.or(old)
        }
    };
    let body_filter_enabled = switch(
        ProviderClearField::BodyFilterEnabled,
        input.body_filter_enabled,
        existing.body_filter_enabled,
    );
    let thinking_rectifier_enabled = switch(
        ProviderClearField::ThinkingRectifierEnabled,
        input.thinking_rectifier_enabled,
        existing.thinking_rectifier_enabled,
    );
    let error_mapper_enabled = switch(
        ProviderClearField::ErrorMapperEnabled,
        input.error_mapper_enabled,
        existing.error_mapper_enabled,
    );
    let model_degradation_chain = pick(
        ProviderClearField::ModelDegradationChain,
        input.model_degradation_chain,
        existing.model_degradation_chain.clone(),
    );
    let model_context_windows = pick(
        ProviderClearField::ModelContextWindows,
        input.model_context_windows,
        existing.model_context_windows.clone(),
    );
    let enabled = input.enabled.unwrap_or(existing.enabled);

    // 影响「能不能连上」的内容变了,旧的验证结论作废。
    let connection_changed = provider_type != existing.provider_type
        || base_url != existing.base_url
        || split_api_keys(api_key.as_deref()) != existing.api_keys()
        || extra_headers != existing.extra_headers
        || anthropic_base_url != existing.anthropic_base_url
        || responses_base_url != existing.responses_base_url
        || protocol != existing.protocol
        || requires_api_key != existing.requires_api_key();

    conn.execute(
        "UPDATE providers SET name=?1, provider_type=?2, base_url=?3, api_key=?4, default_model=?5,
                reasoning_model=?6, supported_models=?7, model_mapping=?8, extra_headers=?9, anthropic_base_url=?10, responses_base_url=?11, protocol=?12, timeout_seconds=?13, auto_cache_control=?14, model_capabilities=?15,
                provider_quirks=?16, body_filter_enabled=?17, thinking_rectifier_enabled=?18, error_mapper_enabled=?19, model_degradation_chain=?20, model_context_windows=?21,
                enabled=?22, updated_at=?23,
                status = CASE WHEN ?25 THEN 'not_tested' ELSE status END,
                last_verified_at = CASE WHEN ?25 THEN NULL ELSE last_verified_at END,
                last_verify_error_code = CASE WHEN ?25 THEN NULL ELSE last_verify_error_code END
         WHERE id=?24",
        params![
            &name,
            &provider_type,
            &base_url,
            &api_key,
            &default_model,
            &reasoning_model,
            &supported_models,
            &model_mapping,
            &extra_headers,
            &anthropic_base_url,
            &responses_base_url,
            &protocol,
            timeout_seconds,
            auto_cache_control,
            &model_capabilities,
            &provider_quirks,
            body_filter_enabled,
            thinking_rectifier_enabled,
            error_mapper_enabled,
            &model_degradation_chain,
            &model_context_windows,
            enabled,
            &now,
            id,
            connection_changed,
        ],
    )?;

    get_by_id(conn, id)
}

/// 文本字段的更新规则:明确清空或传空白 → NULL;传值 → 新值;没传 → 保持。
fn resolve_text(clear: bool, new: Option<String>, old: Option<String>) -> Option<String> {
    if clear {
        return None;
    }
    match new {
        Some(value) if value.trim().is_empty() => None,
        Some(value) => Some(value),
        None => old,
    }
}

fn reject_set_and_clear(input: &UpdateProviderInput) -> Result<(), AppError> {
    use ProviderClearField as F;
    let conflict = input.clear_fields.iter().find(|field| match field {
        F::ApiKey => input.api_key.is_some(),
        F::ReasoningModel => input.reasoning_model.is_some(),
        F::SupportedModels => input.supported_models.is_some(),
        F::ModelMapping => input.model_mapping.is_some(),
        F::ExtraHeaders => input.extra_headers.is_some(),
        F::AnthropicBaseUrl => input.anthropic_base_url.is_some(),
        F::ResponsesBaseUrl => input.responses_base_url.is_some(),
        F::AutoCacheControl => input.auto_cache_control.is_some(),
        F::ModelCapabilities => input.model_capabilities.is_some(),
        F::ProviderQuirks => input.provider_quirks.is_some(),
        F::BodyFilterEnabled => input.body_filter_enabled.is_some(),
        F::ThinkingRectifierEnabled => input.thinking_rectifier_enabled.is_some(),
        F::ErrorMapperEnabled => input.error_mapper_enabled.is_some(),
        F::ModelDegradationChain => input.model_degradation_chain.is_some(),
        F::ModelContextWindows => input.model_context_windows.is_some(),
    });
    match conflict {
        Some(field) => Err(AppError::validation(format!(
            "Field {field:?} cannot be set and cleared in the same update"
        ))),
        None => Ok(()),
    }
}

/// 「是否需要密钥」存在 provider_quirks JSON 里,改 quirks 时不能把它弄丢。
fn with_api_key_requirement(
    quirks_json: Option<String>,
    requires_api_key: bool,
) -> Result<Option<String>, AppError> {
    let mut quirks: serde_json::Map<String, serde_json::Value> = match quirks_json.as_deref() {
        // 旧库里解析不了的内容原样保留,只有需要写入声明时才报错。
        Some(raw) => match serde_json::from_str(raw) {
            Ok(map) => map,
            Err(_) if requires_api_key => return Ok(quirks_json),
            Err(e) => {
                return Err(AppError::validation(format!(
                    "provider_quirks is not a JSON object: {e}"
                )))
            }
        },
        None => serde_json::Map::new(),
    };
    let had_flag = quirks.remove("no_api_key").is_some();
    if requires_api_key {
        if !had_flag {
            return Ok(quirks_json);
        }
    } else {
        quirks.insert("no_api_key".into(), serde_json::Value::Bool(true));
    }
    if quirks.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::Value::Object(quirks).to_string()))
}

fn verification_of(conn: &Connection, id: &str) -> Result<VerificationRecord, AppError> {
    Ok(conn.query_row(
        "SELECT last_verified_at, last_verify_error_code FROM providers WHERE id = ?1",
        [id],
        |r| {
            Ok(VerificationRecord {
                verified_at: r.get(0)?,
                error_code: r.get(1)?,
            })
        },
    )?)
}

/// 带可用性结论的视图。
pub fn view(conn: &Connection, provider: &Provider) -> Result<ProviderView, AppError> {
    Ok(provider.to_view(verification_of(conn, &provider.id)?))
}

/// 多把密钥里只有一部分不通。
pub const SOME_KEYS_FAILED: &str = "some_keys_failed";

/// 网关里真实的请求走通了,就不再说「没验证」。请求开始之后改过配置的不算:
/// 走通的是旧配置。已经验证过的不重复写。测出有一把密钥不通的也不算:走通的是别的那把。
pub fn record_gateway_success(
    conn: &Connection,
    id: &str,
    started_at: chrono::DateTime<chrono::Utc>,
) -> Result<bool, AppError> {
    let changed = conn.execute(
        "UPDATE providers SET status = 'connected', last_verified_at = ?1,
                last_verify_error_code = NULL
         WHERE id = ?2 AND status NOT IN ('connected', 'ok')
           AND julianday(updated_at) <= julianday(?3)
           AND last_verify_error_code IS NOT ?4",
        params![
            chrono::Utc::now().to_rfc3339(),
            id,
            started_at.to_rfc3339(),
            SOME_KEYS_FAILED
        ],
    )?;
    Ok(changed > 0)
}

/// 记录一次测试连接的结果。`tested` 是测试时用的配置快照:测试期间用户改了密钥或地址,
/// 这次结果说明不了新配置,不写入并返回 false。
pub fn record_verification(
    conn: &Connection,
    tested: &Provider,
    error_code: Option<&str>,
) -> Result<bool, AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    let status = if error_code.is_none() {
        "connected"
    } else {
        "failed"
    };
    let changed = conn.execute(
        "UPDATE providers SET status = ?1, last_verified_at = ?2, last_verify_error_code = ?3
         WHERE id = ?4 AND provider_type = ?5 AND base_url = ?6 AND api_key IS ?7
           AND extra_headers IS ?8 AND protocol = ?9
           AND anthropic_base_url IS ?10 AND responses_base_url IS ?11",
        params![
            status,
            &now,
            error_code,
            &tested.id,
            &tested.provider_type,
            &tested.base_url,
            &tested.api_key,
            &tested.extra_headers,
            &tested.protocol,
            &tested.anthropic_base_url,
            &tested.responses_base_url,
        ],
    )?;
    Ok(changed > 0)
}

/// 删除供应商。它是某条线路的首选且线路里还有别人时拒绝,不替用户决定换谁付费。
pub fn delete(conn: &Connection, id: &str) -> Result<bool, AppError> {
    delete_with_replacements(conn, id, &[])
}

/// 删除供应商,并按 `replacements` 为受影响的线路换上用户指定的首选。
pub fn delete_with_replacements(
    conn: &Connection,
    id: &str,
    replacements: &[RoutePrimaryReplacement],
) -> Result<bool, AppError> {
    use crate::storage::route_primary;
    crate::storage::route_profiles::in_savepoint(conn, |c| {
        for r in replacements {
            if r.new_primary_id == id {
                return Err(AppError::validation(
                    "The provider being deleted cannot replace itself",
                ));
            }
            route_primary::check_version(c, &r.profile_id, Some(&r.version))?;
        }
        for r in replacements {
            route_primary::set_primary(c, &r.profile_id, &r.new_primary_id)?;
        }
        let unresolved: Vec<_> = route_primary::delete_impact(c, id)?
            .routes
            .into_iter()
            .filter(|r| r.needs_replacement)
            .map(|r| r.profile_name)
            .collect();
        if !unresolved.is_empty() {
            return Err(AppError::new(
                crate::errors::codes::PROVIDER_DELETE_NEEDS_REPLACEMENT,
                "The provider is the primary of some routes",
            )
            .with_detail(unresolved.join(", "))
            .with_suggestion("Choose a new primary for these routes first."));
        }

        let now = chrono::Utc::now().to_rfc3339();
        c.execute(
            "DELETE FROM route_profile_providers WHERE provider_id = ?1",
            [id],
        )?;
        c.execute(
            "UPDATE route_profiles SET active_provider_id = NULL, updated_at = ?1
             WHERE active_provider_id = ?2",
            params![&now, id],
        )?;
        c.execute(
            "UPDATE gateway_settings SET active_provider_id = NULL, updated_at = ?1
             WHERE id = 1 AND active_provider_id = ?2",
            params![&now, id],
        )?;
        c.execute("DELETE FROM providers WHERE id = ?1", [id])?;
        Ok(true)
    })
}

/// 设为全局备用(线路没有首选时才用)。不加入、不修改任何线路。
pub fn set_active(conn: &Connection, id: &str) -> Result<Provider, AppError> {
    get_by_id(conn, id)?;
    let now = chrono::Utc::now().to_rfc3339();
    crate::storage::route_profiles::in_savepoint(conn, |c| {
        c.execute(
            "UPDATE providers SET is_active = (id = ?2), updated_at = ?1
             WHERE is_active = 1 OR id = ?2",
            params![&now, id],
        )?;
        c.execute(
            "UPDATE gateway_settings SET active_provider_id = ?1, updated_at = ?2 WHERE id = 1",
            params![id, &now],
        )?;
        Ok(())
    })?;
    get_by_id(conn, id)
}

#[cfg(test)]
pub fn update_status(conn: &Connection, id: &str, status: &str) -> Result<(), AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE providers SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, &now, id],
    )?;
    Ok(())
}

pub fn update_supports_vision(
    conn: &Connection,
    id: &str,
    supports_vision: bool,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE providers SET supports_vision = ?1, updated_at = ?2 WHERE id = ?3",
        params![supports_vision, &now, id],
    )?;
    Ok(())
}

pub fn update_supports_cache(
    conn: &Connection,
    id: &str,
    supports_cache: bool,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE providers SET supports_cache = ?1, updated_at = ?2 WHERE id = ?3",
        params![supports_cache, &now, id],
    )?;
    Ok(())
}

pub fn update_model_capabilities(
    conn: &Connection,
    id: &str,
    matrix_json: &str,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE providers SET model_capabilities = ?1, updated_at = ?2 WHERE id = ?3",
        params![matrix_json, &now, id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::provider::ProviderAvailability;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    fn create_test_provider(conn: &Connection, name: &str) -> Provider {
        create(
            conn,
            CreateProviderInput {
                requires_api_key: None,
                name: name.to_string(),
                provider_type: "openai".to_string(),
                base_url: "https://api.openai.com".to_string(),
                api_key: Some("sk-test".to_string()),
                default_model: "gpt-4".to_string(),
                reasoning_model: None,
                supported_models: None,
                model_mapping: None,
                extra_headers: None,
                anthropic_base_url: None,
                responses_base_url: None,
                protocol: r#"["openai_chat_completions"]"#.to_string(),
                timeout_seconds: Some(120),
                auto_cache_control: None,
                model_capabilities: None,
                model_context_windows: None,
                provider_quirks: None,
                body_filter_enabled: None,
                thinking_rectifier_enabled: None,
                error_mapper_enabled: None,
                model_degradation_chain: None,
                enabled: Some(true),
            },
        )
        .unwrap()
    }

    #[test]
    fn test_list_all_returns_single_default() {
        let conn = setup_db();
        let providers = list_all(&conn).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].provider_type, "deepseek");
    }

    #[test]
    fn update_switching_deepseek_to_custom_proxy_clears_official_endpoints() {
        let conn = setup_db();
        let provider = list_all(&conn)
            .unwrap()
            .into_iter()
            .find(|p| p.provider_type == "deepseek")
            .unwrap();
        assert_eq!(
            provider.responses_base_url.as_deref(),
            Some("https://api.deepseek.com")
        );

        let custom = update(
            &conn,
            &provider.id,
            UpdateProviderInput {
                base_url: Some("https://proxy.example.com/v1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(custom.base_url, "https://proxy.example.com/v1");
        assert_eq!(custom.responses_base_url, None);
        assert_eq!(custom.anthropic_base_url, None);
        assert!(!custom.protocol.contains("openai_responses"));

        // 官方 base 下显式清空 responses 端点也能落库，且不会被协议逻辑加回。
        let official = update(
            &conn,
            &provider.id,
            UpdateProviderInput {
                base_url: Some("https://api.deepseek.com".into()),
                responses_base_url: Some(String::new()),
                protocol: Some(r#"["openai_chat_completions","anthropic_messages"]"#.into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(official.responses_base_url, None);
        assert!(!official.protocol.contains("openai_responses"));
    }

    #[test]
    fn test_create_and_get_provider() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "TestProvider");
        assert_eq!(p.name, "TestProvider");
        assert_eq!(p.provider_type, "openai");

        let fetched = get_by_id(&conn, &p.id).unwrap();
        assert_eq!(fetched.id, p.id);
        assert_eq!(fetched.name, "TestProvider");
    }

    #[test]
    fn explicit_switch_adds_provider_to_default_route_candidates() {
        let conn = setup_db();
        let provider = create_test_provider(&conn, "QuickstartProvider");

        crate::storage::route_primary::switch_global(&conn, &provider.id).unwrap();

        let profiles = crate::storage::route_profiles::list_all(&conn).unwrap();
        let default_profiles: Vec<_> = profiles.into_iter().filter(|p| p.is_default).collect();
        assert!(!default_profiles.is_empty());

        for profile in default_profiles {
            let providers =
                crate::storage::route_profiles::list_providers(&conn, &profile.id).unwrap();
            assert!(
                providers
                    .iter()
                    .any(|candidate| candidate.provider_id == provider.id),
                "switched provider should be available in default route profile {}",
                profile.name
            );
        }
    }

    #[test]
    fn test_create_deepseek_fills_v4_defaults_before_mapping() {
        let conn = setup_db();
        let p = create(
            &conn,
            CreateProviderInput {
                requires_api_key: None,
                name: "DeepSeek CLI".to_string(),
                provider_type: "deepseek".to_string(),
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("sk-test".to_string()),
                default_model: "deepseek-flash".to_string(),
                reasoning_model: None,
                supported_models: None,
                model_mapping: None,
                extra_headers: None,
                anthropic_base_url: None,
                responses_base_url: None,
                protocol: r#"["openai_chat_completions"]"#.to_string(),
                timeout_seconds: Some(120),
                auto_cache_control: None,
                model_capabilities: None,
                model_context_windows: None,
                provider_quirks: None,
                body_filter_enabled: None,
                thinking_rectifier_enabled: None,
                error_mapper_enabled: None,
                model_degradation_chain: None,
                enabled: Some(true),
            },
        )
        .unwrap();
        assert_eq!(p.reasoning_model.as_deref(), Some("deepseek-v4-pro"));
        assert_eq!(
            p.supported_models.as_deref(),
            Some(r#"["deepseek-flash","deepseek-v4-pro"]"#)
        );
        assert_eq!(
            p.anthropic_base_url.as_deref(),
            Some("https://api.deepseek.com/anthropic")
        );
        assert_eq!(
            p.responses_base_url.as_deref(),
            Some("https://api.deepseek.com")
        );
        assert!(p.protocol.contains("openai_responses"));
        let mapping: serde_json::Value =
            serde_json::from_str(p.model_mapping.as_deref().unwrap()).unwrap();
        assert_eq!(mapping["gpt-5.5"], "deepseek-flash");
        assert_eq!(mapping["gpt-5.4-mini"], "deepseek-flash");
    }

    #[test]
    fn test_get_by_id_not_found() {
        let conn = setup_db();
        let err = get_by_id(&conn, "nonexistent").unwrap_err();
        assert_eq!(err.code, "NOT_FOUND");
    }

    #[test]
    fn test_update_provider() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "Original");
        let updated = update(
            &conn,
            &p.id,
            UpdateProviderInput {
                name: Some("Updated".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Updated");
    }

    #[test]
    fn test_delete_provider() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "ToDelete");
        let result = delete(&conn, &p.id).unwrap();
        assert!(result);
        assert!(get_by_id(&conn, &p.id).is_err());
    }

    #[test]
    fn test_set_active_provider() {
        let conn = setup_db();
        let p1 = create_test_provider(&conn, "P1");
        let p2 = create_test_provider(&conn, "P2");
        set_active(&conn, &p1.id).unwrap();
        let active1 = get_by_id(&conn, &p1.id).unwrap();
        assert!(active1.is_active);

        set_active(&conn, &p2.id).unwrap();
        let active2 = get_by_id(&conn, &p2.id).unwrap();
        assert!(active2.is_active);
        let inactive1 = get_by_id(&conn, &p1.id).unwrap();
        assert!(!inactive1.is_active);
    }

    #[test]
    fn global_active_provider_updates_only_profiles_tracking_previous_global() {
        let conn = setup_db();
        let p1 = create_test_provider(&conn, "Global1");
        let p2 = create_test_provider(&conn, "Global2");
        let independent = create_test_provider(&conn, "Independent");

        crate::storage::route_primary::switch_global(&conn, &p1.id).unwrap();
        let responses =
            crate::storage::route_profiles::get_default_for_protocol(&conn, "openai_responses")
                .unwrap()
                .unwrap();
        let anthropic =
            crate::storage::route_profiles::get_default_for_protocol(&conn, "anthropic_messages")
                .unwrap()
                .unwrap();
        crate::storage::route_primary::set_primary(&conn, &anthropic.id, &independent.id).unwrap();
        crate::storage::route_primary::set_primary(&conn, &responses.id, &p1.id).unwrap();

        crate::storage::route_primary::switch_global(&conn, &p2.id).unwrap();

        let updated_responses =
            crate::storage::route_profiles::get_by_id(&conn, &responses.id).unwrap();
        let updated_anthropic =
            crate::storage::route_profiles::get_by_id(&conn, &anthropic.id).unwrap();
        assert_eq!(
            updated_responses.active_provider_id.as_deref(),
            Some(p2.id.as_str())
        );
        assert_eq!(
            updated_anthropic.active_provider_id.as_deref(),
            Some(independent.id.as_str()),
            "independent protocol route selection must survive a global Active Provider change"
        );
        assert_eq!(
            crate::storage::gateway_settings::get(&conn)
                .unwrap()
                .active_provider_id
                .as_deref(),
            Some(p2.id.as_str())
        );
    }

    #[test]
    fn set_active_never_joins_or_changes_any_route() {
        let conn = setup_db();
        let before: Vec<_> = route_state(&conn);
        let provider = create_test_provider(&conn, "Newcomer");
        set_active(&conn, &provider.id).unwrap();
        assert_eq!(
            route_state(&conn),
            before,
            "设为全局备用不能悄悄加入线路或改线路首选"
        );
    }

    fn route_state(conn: &Connection) -> Vec<(String, Option<String>, Vec<String>)> {
        crate::storage::route_profiles::list_all(conn)
            .unwrap()
            .into_iter()
            .map(|p| {
                let members = crate::storage::route_profiles::list_providers(conn, &p.id)
                    .unwrap()
                    .into_iter()
                    .map(|m| m.provider_id)
                    .collect();
                (p.id, p.active_provider_id, members)
            })
            .collect()
    }

    #[test]
    fn changing_credentials_endpoint_or_protocol_requires_verification_again() {
        let conn = setup_db();
        let cases = [
            UpdateProviderInput {
                api_key: Some("sk-new".into()),
                ..Default::default()
            },
            UpdateProviderInput {
                base_url: Some("https://proxy.example.com".into()),
                ..Default::default()
            },
            UpdateProviderInput {
                protocol: Some(r#"["anthropic_messages"]"#.into()),
                ..Default::default()
            },
        ];
        for (i, input) in cases.into_iter().enumerate() {
            let p = create_test_provider(&conn, &format!("P{i}"));
            update_status(&conn, &p.id, "connected").unwrap();
            let updated = update(&conn, &p.id, input).unwrap();
            assert_eq!(updated.status, "not_tested", "case {i}");
        }
        let p = create_test_provider(&conn, "Rename");
        update_status(&conn, &p.id, "connected").unwrap();
        let updated = update(
            &conn,
            &p.id,
            UpdateProviderInput {
                name: Some("Renamed".into()),
                api_key: Some("sk-test".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.status, "connected", "内容没变不需要重新验证");
    }

    fn full_provider(conn: &Connection) -> Provider {
        create(
            conn,
            CreateProviderInput {
                name: "Full".into(),
                provider_type: "deepseek".into(),
                base_url: "https://proxy.example.com/v1".into(),
                api_key: Some("sk-test".into()),
                default_model: "m".into(),
                reasoning_model: Some("r".into()),
                supported_models: Some(r#"["m","r"]"#.into()),
                model_mapping: Some(r#"{"a":"m"}"#.into()),
                extra_headers: Some(r#"{"x-a":"1"}"#.into()),
                protocol: r#"["openai_chat_completions"]"#.into(),
                auto_cache_control: Some(true),
                model_capabilities: Some(r#"{"m":["text"]}"#.into()),
                provider_quirks: Some(r#"{"unsupported_fields":["x"]}"#.into()),
                body_filter_enabled: Some(1),
                thinking_rectifier_enabled: Some(0),
                error_mapper_enabled: Some(1),
                model_degradation_chain: Some(r#"{"m":["r"]}"#.into()),
                model_context_windows: Some(r#"{"m":1000}"#.into()),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn update_distinguishes_absent_from_explicitly_cleared() {
        use ProviderClearField::*;
        let conn = setup_db();
        let p = full_provider(&conn);

        // 前端实际发来的 JSON:缺省和 null 都是「不改」。
        let untouched: UpdateProviderInput =
            serde_json::from_str(r#"{"name":"N","reasoning_model":null}"#).unwrap();
        let same = update(&conn, &p.id, untouched).unwrap();
        assert_eq!(same.reasoning_model, p.reasoning_model);
        assert_eq!(same.model_mapping, p.model_mapping);

        let cleared = update(
            &conn,
            &p.id,
            UpdateProviderInput {
                clear_fields: vec![
                    ReasoningModel,
                    SupportedModels,
                    ModelMapping,
                    ExtraHeaders,
                    AutoCacheControl,
                    ModelCapabilities,
                    ProviderQuirks,
                    BodyFilterEnabled,
                    ThinkingRectifierEnabled,
                    ErrorMapperEnabled,
                    ModelDegradationChain,
                    ModelContextWindows,
                ],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared.reasoning_model, None);
        assert_eq!(cleared.supported_models, None);
        assert_eq!(cleared.extra_headers, None);
        assert_eq!(cleared.auto_cache_control, None);
        assert_eq!(cleared.model_capabilities, None);
        assert_eq!(cleared.provider_quirks, None);
        assert_eq!(cleared.body_filter_enabled, None);
        assert_eq!(cleared.thinking_rectifier_enabled, None);
        assert_eq!(cleared.error_mapper_enabled, None);
        assert_eq!(cleared.model_degradation_chain, None);
        assert_eq!(cleared.model_context_windows, None);
        assert_eq!(cleared.resolve_model("a"), "m");
        assert_eq!(cleared.model_mapping.as_deref(), Some("{}"));
    }

    #[test]
    fn cleared_mapping_is_not_refilled_by_recommendations() {
        use crate::storage::recommended_mappings::{supplement_provider, MappingProfile};
        let conn = setup_db();
        let p = full_provider(&conn);
        update(
            &conn,
            &p.id,
            UpdateProviderInput {
                clear_fields: vec![ProviderClearField::ModelMapping],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            supplement_provider(&conn, &p.id, MappingProfile::All).unwrap(),
            0
        );
        assert_eq!(
            get_by_id(&conn, &p.id).unwrap().model_mapping.as_deref(),
            Some("{}")
        );
    }

    #[test]
    fn setting_and_clearing_the_same_field_is_rejected() {
        let conn = setup_db();
        let p = full_provider(&conn);
        let err = update(
            &conn,
            &p.id,
            UpdateProviderInput {
                reasoning_model: Some("x".into()),
                clear_fields: vec![ProviderClearField::ReasoningModel],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
    }

    #[test]
    fn availability_maps_legacy_status_and_credentials() {
        use ProviderAvailability::*;
        let conn = setup_db();
        let p = create_test_provider(&conn, "A");
        let with = |f: &dyn Fn(&mut Provider)| {
            let mut copy = p.clone();
            f(&mut copy);
            copy.availability()
        };
        assert_eq!(p.availability(), Unverified);
        assert_eq!(with(&|p| p.status = "connected".into()), Verified);
        assert_eq!(with(&|p| p.status = "ok".into()), Verified);
        assert_eq!(with(&|p| p.status = "failed".into()), VerificationFailed);
        assert_eq!(with(&|p| p.status = "whatever".into()), Unverified);
        for empty in [None, Some(""), Some("[]"), Some(r#"[""," "]"#)] {
            assert_eq!(
                with(&|p| {
                    p.api_key = empty.map(String::from);
                    p.status = "connected".into();
                }),
                MissingCredentials,
                "{empty:?}"
            );
        }
        assert_eq!(
            with(&|p| {
                p.enabled = false;
                p.api_key = None;
            }),
            Disabled
        );
    }

    #[test]
    fn keyless_provider_needs_an_explicit_declaration_not_an_address_guess() {
        let conn = setup_db();
        let local = |name: &str, requires: Option<bool>| {
            create(
                &conn,
                CreateProviderInput {
                    name: name.into(),
                    provider_type: "custom_openai_compatible".into(),
                    base_url: "http://127.0.0.1:11434/v1".into(),
                    default_model: "llama".into(),
                    protocol: r#"["openai_chat_completions"]"#.into(),
                    requires_api_key: requires,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        assert_eq!(
            local("undeclared", None).availability(),
            ProviderAvailability::MissingCredentials
        );
        let keyless = local("ollama", Some(false));
        assert_eq!(keyless.availability(), ProviderAvailability::Unverified);

        // 清空 quirks 不能顺带丢掉声明。
        let kept = update(
            &conn,
            &keyless.id,
            UpdateProviderInput {
                clear_fields: vec![ProviderClearField::ProviderQuirks],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!kept.requires_api_key());
        let now_required = update(
            &conn,
            &keyless.id,
            UpdateProviderInput {
                requires_api_key: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            now_required.availability(),
            ProviderAvailability::MissingCredentials
        );
    }

    #[test]
    fn verification_result_is_recorded_only_for_the_tested_configuration() {
        let conn = setup_db();
        let tested = create_test_provider(&conn, "V");
        assert!(record_verification(&conn, &tested, Some("invalid_api_key")).unwrap());
        let failed = view(&conn, &get_by_id(&conn, &tested.id).unwrap()).unwrap();
        assert_eq!(
            failed.availability,
            ProviderAvailability::VerificationFailed
        );
        assert_eq!(
            failed.last_verify_error_code.as_deref(),
            Some("invalid_api_key")
        );
        assert!(failed.last_verified_at.is_some());

        let changed = update(
            &conn,
            &tested.id,
            UpdateProviderInput {
                api_key: Some("sk-other".into()),
                ..Default::default()
            },
        )
        .unwrap();
        // 旧密钥的测试此时才返回成功。
        assert!(!record_verification(&conn, &tested, None).unwrap());
        let v = view(&conn, &get_by_id(&conn, &changed.id).unwrap()).unwrap();
        assert_eq!(v.availability, ProviderAvailability::Unverified);
        assert_eq!(v.last_verified_at, None);
        assert_eq!(v.last_verify_error_code, None);
    }

    #[test]
    fn a_real_request_verifies_the_provider_unless_it_was_edited_meanwhile() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "V");
        let before_edit = chrono::Utc::now() - chrono::Duration::minutes(1);
        assert!(!record_gateway_success(&conn, &p.id, before_edit).unwrap());
        let unchanged = view(&conn, &get_by_id(&conn, &p.id).unwrap()).unwrap();
        assert_eq!(unchanged.availability, ProviderAvailability::Unverified);

        assert!(record_verification(&conn, &p, Some("invalid_api_key")).unwrap());
        let later = chrono::Utc::now() + chrono::Duration::seconds(1);
        assert!(record_gateway_success(&conn, &p.id, later).unwrap());
        let v = view(&conn, &get_by_id(&conn, &p.id).unwrap()).unwrap();
        assert_eq!(v.availability, ProviderAvailability::Verified);
        assert_eq!(v.last_verify_error_code, None);
        assert!(v.last_verified_at.is_some());
        // 已经验证过就不再写库。
        assert!(!record_gateway_success(&conn, &p.id, later).unwrap());

        // 有一把密钥不通时,另一把走通说明不了它好了。
        assert!(record_verification(&conn, &p, Some(SOME_KEYS_FAILED)).unwrap());
        assert!(!record_gateway_success(&conn, &p.id, later).unwrap());
    }

    #[test]
    fn deleting_global_fallback_does_not_pick_another_paid_provider() {
        let conn = setup_db();
        let a = create_test_provider(&conn, "A");
        create_test_provider(&conn, "B");
        set_active(&conn, &a.id).unwrap();
        delete(&conn, &a.id).unwrap();
        assert!(list_all(&conn).unwrap().iter().all(|p| !p.is_active));
        assert_eq!(
            crate::storage::gateway_settings::get(&conn)
                .unwrap()
                .active_provider_id,
            None
        );
    }

    #[test]
    fn test_update_status() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "StatusTest");
        update_status(&conn, &p.id, "ok").unwrap();
        let updated = get_by_id(&conn, &p.id).unwrap();
        assert_eq!(updated.status, "ok");
    }

    #[test]
    fn test_update_supports_vision() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "VisionTest");
        update_supports_vision(&conn, &p.id, true).unwrap();
        let updated = get_by_id(&conn, &p.id).unwrap();
        assert_eq!(updated.supports_vision, Some(true));
    }

    #[test]
    fn test_update_supports_cache() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "CacheTest");
        update_supports_cache(&conn, &p.id, true).unwrap();
        let updated = get_by_id(&conn, &p.id).unwrap();
        assert_eq!(updated.supports_cache, Some(true));
    }

    #[test]
    fn test_update_model_capabilities() {
        let conn = setup_db();
        let p = create_test_provider(&conn, "CapTest");
        let matrix = r#"{"gpt-4":["text","vision"]}"#;
        update_model_capabilities(&conn, &p.id, matrix).unwrap();
        let updated = get_by_id(&conn, &p.id).unwrap();
        assert_eq!(updated.model_capabilities, Some(matrix.to_string()));
    }
}
