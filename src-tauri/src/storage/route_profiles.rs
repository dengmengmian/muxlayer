use rusqlite::{params, Connection};

use crate::errors::AppError;
use crate::models::route_profile::*;

pub fn list_all(conn: &Connection) -> Result<Vec<RouteProfileView>, AppError> {
    crate::storage::route_primary::view_all(conn)
}

pub fn get_by_id(conn: &Connection, id: &str) -> Result<RouteProfile, AppError> {
    conn.query_row(
        "SELECT id, name, input_protocol, mode, active_provider_id, enabled, is_default, created_at, updated_at, selection_strategy
         FROM route_profiles WHERE id = ?1",
        [id],
        |row| Ok(RouteProfile {
            id: row.get(0)?, name: row.get(1)?,
            input_protocol: row.get(2)?, mode: row.get(3)?, active_provider_id: row.get(4)?,
            enabled: row.get(5)?, is_default: row.get(6)?, created_at: row.get(7)?, updated_at: row.get(8)?,
            selection_strategy: row.get(9)?,
        }),
    ).map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => AppError::new(crate::errors::codes::ROUTE_PROFILE_NOT_FOUND, format!("Route profile '{id}' not found")),
        other => AppError::database(other),
    })
}

pub fn get_default_for_protocol(
    conn: &Connection,
    input_protocol: &str,
) -> Result<Option<RouteProfile>, AppError> {
    let result = conn.query_row(
        "SELECT id, name, input_protocol, mode, active_provider_id, enabled, is_default, created_at, updated_at, selection_strategy
         FROM route_profiles WHERE is_default = 1 AND input_protocol = ?1 AND enabled = 1 LIMIT 1",
        [input_protocol],
        |row| Ok(RouteProfile {
            id: row.get(0)?, name: row.get(1)?,
            input_protocol: row.get(2)?, mode: row.get(3)?, active_provider_id: row.get(4)?,
            enabled: row.get(5)?, is_default: row.get(6)?, created_at: row.get(7)?, updated_at: row.get(8)?,
            selection_strategy: row.get(9)?,
        }),
    );
    match result {
        Ok(p) => Ok(Some(p)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(AppError::database(e)),
    }
}

pub fn create(conn: &Connection, input: CreateRouteProfileInput) -> Result<RouteProfile, AppError> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let mode = input.mode.unwrap_or_else(|| "manual".to_string());

    conn.execute(
        "INSERT INTO route_profiles (id, name, client_type, input_protocol, mode, enabled, is_default, created_at, updated_at)
         VALUES (?1, ?2, '', ?3, ?4, 1, 0, ?5, ?5)",
        params![&id, &input.name, &input.input_protocol, &mode, &now],
    )?;
    get_by_id(conn, &id)
}

pub fn update(
    conn: &Connection,
    id: &str,
    input: UpdateRouteProfileInput,
) -> Result<RouteProfile, AppError> {
    let existing = get_by_id(conn, id)?;
    if existing.is_default && input.enabled == Some(false) {
        return Err(AppError::new(
            crate::errors::codes::ROUTE_PROFILE_DISABLE_DEFAULT_FORBIDDEN,
            "Cannot disable the default route profile",
        )
        .with_suggestion("Make another route the default first."));
    }
    let now = chrono::Utc::now().to_rfc3339();
    let name = input.name.unwrap_or(existing.name);
    let mode = input.mode.unwrap_or_else(|| existing.mode.clone());
    // 手动看指定的供应商、故障转移看顺序;切换模式时首选不能跟着悄悄换人。
    let keep_primary = if mode != existing.mode {
        crate::storage::route_primary::primary_of(conn, id)?
    } else {
        None
    };
    let selection_strategy = input
        .selection_strategy
        .unwrap_or(existing.selection_strategy);
    let enabled = input.enabled.unwrap_or(existing.enabled);

    in_savepoint(conn, |c| {
        c.execute(
            "UPDATE route_profiles SET name=?1, mode=?2, selection_strategy=?3, enabled=?4, updated_at=?5 WHERE id=?6",
            params![&name, &mode, &selection_strategy, enabled, &now, id],
        )?;
        if let Some(primary) = &keep_primary {
            crate::storage::route_primary::keep_primary_after_mode_change(c, id, primary)?;
        }
        Ok(())
    })?;
    get_by_id(conn, id)
}

pub fn delete(conn: &Connection, id: &str) -> Result<bool, AppError> {
    let profile = get_by_id(conn, id)?;
    if profile.is_default {
        return Err(AppError::new(
            crate::errors::codes::ROUTE_PROFILE_DELETE_DEFAULT_FORBIDDEN,
            "Cannot delete the default route profile",
        ));
    }
    in_savepoint(conn, |c| {
        c.execute(
            "DELETE FROM route_profile_providers WHERE route_profile_id = ?1",
            [id],
        )?;
        c.execute("DELETE FROM route_profiles WHERE id = ?1", [id])?;
        Ok(())
    })?;
    Ok(true)
}

/// 多语句写操作的原子包装。独立调用时开写事务;调用方(如 route_templates)
/// 已在事务里时用 SAVEPOINT 嵌套,失败只回滚这一段。
/// 语句失败或提交失败(如延迟约束)都回滚,保证连接回到进入前的事务状态,
/// 不会在池化连接上遗留写事务、永久持有写锁。
pub(crate) fn in_savepoint<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    if conn.is_autocommit() {
        // 提前返回或 commit 失败时 Transaction 在 Drop 里 ROLLBACK。
        let tx = crate::storage::db::begin_write(conn)?;
        let value = f(&tx)?;
        tx.commit()?;
        return Ok(value);
    }
    conn.execute_batch("SAVEPOINT route_profiles_write")?;
    let result = f(conn).and_then(|v| {
        conn.execute_batch("RELEASE route_profiles_write")?;
        Ok(v)
    });
    result.map_err(|e| {
        match conn.execute_batch("ROLLBACK TO route_profiles_write; RELEASE route_profiles_write") {
            Ok(()) => e,
            Err(rb) => e.with_detail(format!("rollback failed: {rb}")),
        }
    })
}

pub fn set_default(conn: &Connection, id: &str) -> Result<RouteProfile, AppError> {
    let profile = get_by_id(conn, id)?;
    let now = chrono::Utc::now().to_rfc3339();
    in_savepoint(conn, |c| {
        // Clear default for same input_protocol
        c.execute(
            "UPDATE route_profiles SET is_default = 0, updated_at = ?1 WHERE input_protocol = ?2",
            params![&now, &profile.input_protocol],
        )?;
        c.execute(
            "UPDATE route_profiles SET is_default = 1, enabled = 1, updated_at = ?1 WHERE id = ?2",
            params![&now, id],
        )?;
        Ok(())
    })?;
    get_by_id(conn, id)
}

pub fn set_active_provider(
    conn: &Connection,
    profile_id: &str,
    provider_id: &str,
) -> Result<RouteProfile, AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    in_savepoint(conn, |c| {
        // A protocol route profile owns only its own active provider. The
        // global Active Provider is an independent fallback and must not be
        // overwritten by this protocol-specific choice.
        let changed = c.execute(
            "UPDATE route_profiles SET active_provider_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![provider_id, &now, profile_id],
        )?;
        if changed == 0 {
            return Err(AppError::new(
                crate::errors::codes::ROUTE_PROFILE_NOT_FOUND,
                format!("Route profile '{profile_id}' not found"),
            ));
        }
        Ok(())
    })?;

    get_by_id(conn, profile_id)
}

// ── Route Profile Providers ──

pub fn list_providers(
    conn: &Connection,
    profile_id: &str,
) -> Result<Vec<RouteProfileProviderView>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT rpp.id, rpp.provider_id, p.name, p.provider_type, p.protocol,
                CASE WHEN p.anthropic_base_url IS NOT NULL AND p.anthropic_base_url != '' THEN 1 ELSE 0 END,
                p.supports_vision, p.model_capabilities,
                rpp.priority, rpp.enabled,
                rpp.model_override, rpp.cooldown_seconds,
                rpp.failover_on_status_codes, rpp.failover_on_error_keywords, rpp.routing_conditions,
                COALESCE(prs.available, 1), prs.cooldown_until, COALESCE(prs.consecutive_failures, 0)
         FROM route_profile_providers rpp
         JOIN providers p ON p.id = rpp.provider_id
         LEFT JOIN provider_runtime_status prs ON prs.provider_id = rpp.provider_id
         WHERE rpp.route_profile_id = ?1
         ORDER BY rpp.priority ASC",
    )?;

    let rows = stmt.query_map([profile_id], |row| {
        Ok(RouteProfileProviderView {
            id: row.get(0)?,
            provider_id: row.get(1)?,
            provider_name: row.get(2)?,
            provider_type: row.get(3)?,
            provider_protocol: row.get(4)?,
            has_anthropic_url: row.get(5)?,
            supports_vision: row.get(6)?,
            model_capabilities: row.get(7)?,
            priority: row.get(8)?,
            enabled: row.get(9)?,
            model_override: row.get(10)?,
            cooldown_seconds: row.get(11)?,
            failover_on_status_codes: row.get(12)?,
            failover_on_error_keywords: row.get(13)?,
            routing_conditions: row.get(14)?,
            runtime_available: row.get(15)?,
            cooldown_until: row.get(16)?,
            consecutive_failures: row.get(17)?,
        })
    })?;

    rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
}

pub fn add_provider(
    conn: &Connection,
    profile_id: &str,
    provider_id: &str,
    input: AddProviderToRouteInput,
) -> Result<(), AppError> {
    let dup: i64 = conn.query_row(
        "SELECT COUNT(*) FROM route_profile_providers WHERE route_profile_id=?1 AND provider_id=?2",
        params![profile_id, provider_id],
        |row| row.get(0),
    )?;
    if dup > 0 {
        return Err(AppError::new(
            crate::errors::codes::ROUTE_PROVIDER_DUPLICATED,
            "Provider is already in this route profile",
        ));
    }

    let now = chrono::Utc::now().to_rfc3339();
    let priority = input.priority.unwrap_or_else(|| {
        let max: i64 = conn.query_row(
            "SELECT COALESCE(MAX(priority), 0) FROM route_profile_providers WHERE route_profile_id=?1",
            [profile_id], |row| row.get(0),
        ).unwrap_or(0);
        max + 1
    });

    let default_codes = serde_json::json!([402, 429, 500, 502, 503, 504]).to_string();
    let default_kw = serde_json::json!([
        "quota",
        "insufficient balance",
        "rate limit",
        "too many requests",
        "timeout"
    ])
    .to_string();

    conn.execute(
        "INSERT INTO route_profile_providers (id, route_profile_id, provider_id, priority, enabled, model_override, cooldown_seconds, failover_on_status_codes, failover_on_error_keywords, routing_conditions, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![
            uuid::Uuid::new_v4().to_string(), profile_id, provider_id, priority,
            input.model_override, input.cooldown_seconds.unwrap_or(600),
            input.failover_on_status_codes.as_deref().unwrap_or(&default_codes),
            input.failover_on_error_keywords.as_deref().unwrap_or(&default_kw),
            input.routing_conditions,
            &now,
        ],
    )?;

    conn.execute(
        "INSERT OR IGNORE INTO provider_runtime_status (provider_id, available, consecutive_failures, quota_exhausted, updated_at) VALUES (?1, 1, 0, 0, ?2)",
        params![provider_id, &now],
    )?;

    Ok(())
}

pub fn remove_provider(
    conn: &Connection,
    profile_id: &str,
    provider_id: &str,
) -> Result<(), AppError> {
    let profile = get_by_id(conn, profile_id)?;
    let others = list_providers(conn, profile_id)?
        .iter()
        .any(|m| m.provider_id != provider_id);
    let is_primary = crate::storage::route_primary::primary_of(conn, profile_id)?.as_deref()
        == Some(provider_id);
    // 手动模式只用首选一家。移除它等于换一家付费,必须由用户指定换成谁。
    if profile.mode == "manual" && is_primary && others {
        return Err(AppError::new(
            crate::errors::codes::ROUTE_PRIMARY_REMOVE_FORBIDDEN,
            "The provider is the primary of this route",
        )
        .with_suggestion("Set another provider as the primary first."));
    }
    in_savepoint(conn, |c| {
        c.execute(
            "DELETE FROM route_profile_providers WHERE route_profile_id=?1 AND provider_id=?2",
            params![profile_id, provider_id],
        )?;
        c.execute(
            "UPDATE route_profiles SET active_provider_id = NULL
             WHERE id = ?1 AND active_provider_id = ?2",
            params![profile_id, provider_id],
        )?;
        Ok(())
    })
}

pub fn reorder_providers(
    conn: &Connection,
    profile_id: &str,
    provider_ids: &[String],
) -> Result<(), AppError> {
    let mut current: Vec<String> = list_providers(conn, profile_id)?
        .into_iter()
        .map(|m| m.provider_id)
        .collect();
    let mut requested = provider_ids.to_vec();
    current.sort();
    requested.sort();
    if current != requested {
        return Err(AppError::validation(
            "The new order must list every provider of the route exactly once",
        ));
    }
    let now = chrono::Utc::now().to_rfc3339();
    in_savepoint(conn, |c| {
        for (i, pid) in provider_ids.iter().enumerate() {
            c.execute(
                "UPDATE route_profile_providers SET priority=?1, updated_at=?2 WHERE route_profile_id=?3 AND provider_id=?4",
                params![(i + 1) as i64, &now, profile_id, pid],
            )?;
        }
        Ok(())
    })
}

pub fn update_provider_conditions(
    conn: &Connection,
    profile_id: &str,
    provider_id: &str,
    routing_conditions: Option<&str>,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE route_profile_providers SET routing_conditions=?1, updated_at=?2 WHERE route_profile_id=?3 AND provider_id=?4",
        params![routing_conditions, &now, profile_id, provider_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::provider::CreateProviderInput;
    use crate::models::route_profile::{
        AddProviderToRouteInput, CreateRouteProfileInput, UpdateRouteProfileInput,
    };
    use crate::storage::providers;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    fn create_test_provider(conn: &Connection) -> String {
        let p = providers::create(
            conn,
            CreateProviderInput {
                requires_api_key: None,
                name: "TestProvider".to_string(),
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
                provider_quirks: None,
                body_filter_enabled: None,
                thinking_rectifier_enabled: None,
                error_mapper_enabled: None,
                model_degradation_chain: None,
                model_context_windows: None,
                enabled: Some(true),
            },
        )
        .unwrap();
        p.id
    }

    #[test]
    fn test_create_and_get_route_profile() {
        let conn = setup_db();
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "TestProfile".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: Some("manual".to_string()),
            },
        )
        .unwrap();
        assert_eq!(profile.name, "TestProfile");
        assert_eq!(profile.input_protocol, "openai_responses");
        assert_eq!(profile.mode, "manual");

        let fetched = get_by_id(&conn, &profile.id).unwrap();
        assert_eq!(fetched.id, profile.id);
    }

    #[test]
    fn test_update_route_profile() {
        let conn = setup_db();
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "Original".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();
        let updated = update(
            &conn,
            &profile.id,
            UpdateRouteProfileInput {
                name: Some("Updated".to_string()),
                mode: None,
                selection_strategy: None,
                enabled: None,
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Updated");
    }

    #[test]
    fn test_set_default_route_profile() {
        let conn = setup_db();
        let p1 = create(
            &conn,
            CreateRouteProfileInput {
                name: "P1".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();
        let default = set_default(&conn, &p1.id).unwrap();
        assert!(default.is_default);
    }

    #[test]
    fn test_delete_route_profile_prevents_default() {
        let conn = setup_db();
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "ToDelete".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();
        let _ = set_default(&conn, &profile.id);
        let err = delete(&conn, &profile.id).unwrap_err();
        assert_eq!(err.code, "ROUTE_PROFILE_DELETE_DEFAULT_FORBIDDEN");
    }

    #[test]
    fn test_add_and_remove_provider_from_route() {
        let conn = setup_db();
        let provider_id = create_test_provider(&conn);
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "WithProvider".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();

        add_provider(
            &conn,
            &profile.id,
            &provider_id,
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap();

        let providers = list_providers(&conn, &profile.id).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].provider_id, provider_id);

        remove_provider(&conn, &profile.id, &provider_id).unwrap();
        let providers_after = list_providers(&conn, &profile.id).unwrap();
        assert!(providers_after.is_empty());
    }

    #[test]
    fn test_add_provider_duplicate_fails() {
        let conn = setup_db();
        let provider_id = create_test_provider(&conn);
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "DupTest".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();

        add_provider(
            &conn,
            &profile.id,
            &provider_id,
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap();

        let err = add_provider(
            &conn,
            &profile.id,
            &provider_id,
            AddProviderToRouteInput {
                priority: Some(2),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "ROUTE_PROVIDER_DUPLICATED");
    }

    #[test]
    fn test_reorder_providers() {
        let conn = setup_db();
        let pid1 = create_test_provider(&conn);
        let pid2 = create_test_provider(&conn);
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "Reorder".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();

        add_provider(
            &conn,
            &profile.id,
            &pid1,
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap();
        add_provider(
            &conn,
            &profile.id,
            &pid2,
            AddProviderToRouteInput {
                priority: Some(2),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap();

        reorder_providers(&conn, &profile.id, &[pid2.clone(), pid1.clone()]).unwrap();
        let providers = list_providers(&conn, &profile.id).unwrap();
        assert_eq!(providers[0].provider_id, pid2);
        assert_eq!(providers[1].provider_id, pid1);
    }

    #[test]
    fn test_update_provider_conditions() {
        let conn = setup_db();
        let provider_id = create_test_provider(&conn);
        let profile = create(
            &conn,
            CreateRouteProfileInput {
                name: "Conditions".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();

        add_provider(
            &conn,
            &profile.id,
            &provider_id,
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap();

        let cond = r#"{"has_images":true}"#;
        update_provider_conditions(&conn, &profile.id, &provider_id, Some(cond)).unwrap();
        let providers = list_providers(&conn, &profile.id).unwrap();
        assert_eq!(providers[0].routing_conditions, Some(cond.to_string()));
    }

    #[test]
    fn test_get_default_for_protocol() {
        let conn = setup_db();
        // Migrations seed default profiles; we should find one for openai_responses
        let default = get_default_for_protocol(&conn, "openai_responses").unwrap();
        assert!(default.is_some());
    }

    #[test]
    fn default_route_cannot_be_disabled_into_no_default() {
        let conn = setup_db();
        let profile = get_default_for_protocol(&conn, "openai_responses")
            .unwrap()
            .unwrap();
        let result = update(
            &conn,
            &profile.id,
            UpdateRouteProfileInput {
                name: None,
                mode: None,
                selection_strategy: None,
                enabled: Some(false),
            },
        );
        assert_eq!(
            result.unwrap_err().code,
            "ROUTE_PROFILE_DISABLE_DEFAULT_FORBIDDEN"
        );
        assert!(get_default_for_protocol(&conn, "openai_responses")
            .unwrap()
            .is_some());
    }

    #[test]
    fn making_a_disabled_route_default_enables_it() {
        let conn = setup_db();
        let created = create(
            &conn,
            CreateRouteProfileInput {
                name: "Second".into(),
                input_protocol: "openai_responses".into(),
                mode: None,
            },
        )
        .unwrap();
        update(
            &conn,
            &created.id,
            UpdateRouteProfileInput {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let view = crate::storage::route_primary::view(&conn, &created.id).unwrap();
        assert_eq!(
            view.not_in_effect_reason,
            Some(RouteNotInEffectReason::Disabled)
        );
        set_default(&conn, &created.id).unwrap();
        assert_eq!(
            get_default_for_protocol(&conn, "openai_responses")
                .unwrap()
                .unwrap()
                .id,
            created.id
        );
    }

    #[test]
    fn manual_route_refuses_to_remove_its_primary_while_others_remain() {
        let conn = setup_db();
        let profile = get_default_for_protocol(&conn, "openai_responses")
            .unwrap()
            .unwrap();
        let seed = profile.active_provider_id.unwrap();
        let other = create_test_provider(&conn);
        add_provider(&conn, &profile.id, &other, Default::default()).unwrap();
        let err = remove_provider(&conn, &profile.id, &seed).unwrap_err();
        assert_eq!(err.code, "ROUTE_PRIMARY_REMOVE_FORBIDDEN");
        remove_provider(&conn, &profile.id, &other).unwrap();
        remove_provider(&conn, &profile.id, &seed).unwrap();
        assert_eq!(
            get_by_id(&conn, &profile.id).unwrap().active_provider_id,
            None
        );
    }

    #[test]
    fn reorder_must_list_every_member_once() {
        let conn = setup_db();
        let profile = get_default_for_protocol(&conn, "openai_responses")
            .unwrap()
            .unwrap();
        let other = create_test_provider(&conn);
        add_provider(&conn, &profile.id, &other, Default::default()).unwrap();
        assert_eq!(
            reorder_providers(&conn, &profile.id, &[other])
                .unwrap_err()
                .code,
            "VALIDATION_ERROR"
        );
    }

    fn default_ids(conn: &Connection, protocol: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT id FROM route_profiles WHERE input_protocol = ?1 AND is_default = 1")
            .unwrap();
        stmt.query_map([protocol], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    #[test]
    fn set_default_is_atomic_when_second_statement_fails() {
        // 复现:set_default 先清空同协议 default 再设新 default,两条语句无事务。
        // 第二条失败(BUSY / 崩溃)会留下"该协议无 default",网关报 No route profile。
        let conn = setup_db();
        let old = default_ids(&conn, "openai_responses");
        assert_eq!(old.len(), 1);
        let p = create(
            &conn,
            CreateRouteProfileInput {
                name: "New".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();
        // 用触发器让"设新 default"那条 UPDATE 失败,模拟中途出错。
        conn.execute_batch(&format!(
            "CREATE TRIGGER fail_set_default BEFORE UPDATE OF is_default ON route_profiles
             WHEN NEW.is_default = 1 AND NEW.id = '{}'
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
            p.id
        ))
        .unwrap();

        assert!(set_default(&conn, &p.id).is_err());
        assert_eq!(
            default_ids(&conn, "openai_responses"),
            old,
            "失败后旧 default 必须保留"
        );
        assert!(conn.is_autocommit(), "失败后不应遗留未结束的事务");
    }

    #[test]
    fn delete_is_atomic_when_profile_delete_fails() {
        let conn = setup_db();
        let provider_id = create_test_provider(&conn);
        let p = create(
            &conn,
            CreateRouteProfileInput {
                name: "Del".to_string(),
                input_protocol: "openai_responses".to_string(),
                mode: None,
            },
        )
        .unwrap();
        add_provider(
            &conn,
            &p.id,
            &provider_id,
            AddProviderToRouteInput {
                priority: None,
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_delete BEFORE DELETE ON route_profiles
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();

        assert!(delete(&conn, &p.id).is_err());
        let members: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM route_profile_providers WHERE route_profile_id = ?1",
                [&p.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(members, 1, "profile 删除失败时成员不能已被删掉");
        assert!(conn.is_autocommit());
    }

    #[test]
    fn set_active_provider_does_not_overwrite_global_active_provider() {
        let conn = setup_db();
        let new_provider = create_test_provider(&conn);
        let profile = get_default_for_protocol(&conn, "openai_responses")
            .unwrap()
            .unwrap();
        let global_before = crate::storage::gateway_settings::get(&conn)
            .unwrap()
            .active_provider_id;
        let active_before: Vec<String> = conn
            .prepare("SELECT id FROM providers WHERE is_active = 1")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();

        set_active_provider(&conn, &profile.id, &new_provider).unwrap();

        let rp = get_by_id(&conn, &profile.id).unwrap();
        assert_eq!(
            rp.active_provider_id.as_deref(),
            Some(new_provider.as_str())
        );
        assert_eq!(
            crate::storage::gateway_settings::get(&conn)
                .unwrap()
                .active_provider_id,
            global_before,
            "protocol-level active provider must not overwrite global Active Provider"
        );
        let active_after: Vec<String> = conn
            .prepare("SELECT id FROM providers WHERE is_active = 1")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(active_after, active_before);
    }

    #[test]
    fn set_active_provider_works_inside_outer_transaction() {
        // route_templates 在外层事务里调用 set_active_provider,内部不能再 BEGIN。
        let conn = setup_db();
        let new_provider = create_test_provider(&conn);
        let profile = get_default_for_protocol(&conn, "openai_responses")
            .unwrap()
            .unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        set_active_provider(&tx, &profile.id, &new_provider).unwrap();
        tx.commit().unwrap();
        let rp = get_by_id(&conn, &profile.id).unwrap();
        assert_eq!(
            rp.active_provider_id.as_deref(),
            Some(new_provider.as_str())
        );
    }

    /// 先读后写的保存,读写之间另一个连接(网关写日志)提交了,不能报「数据库被锁」。
    #[test]
    fn in_savepoint_survives_a_commit_from_another_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("busy.db");
        let open = || {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL;")
                .unwrap();
            conn
        };
        let saving = open();
        saving
            .execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY)")
            .unwrap();
        let logging = open();
        let mut log_write = None;
        in_savepoint(&saving, |c| {
            let _: i64 = c.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))?;
            log_write = Some(std::thread::spawn(move || {
                logging.execute("INSERT INTO t VALUES (1)", [])
            }));
            std::thread::sleep(std::time::Duration::from_millis(100));
            c.execute("INSERT INTO t VALUES (2)", [])?;
            Ok(())
        })
        .expect("保存要等对方写完,而不是直接失败");
        log_write
            .unwrap()
            .join()
            .unwrap()
            .expect("日志写入也要成功");
        let rows: i64 = saving
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 2);
    }

    #[test]
    fn in_savepoint_rolls_back_when_release_fails() {
        // 最外层 RELEASE 等同 COMMIT,可能失败(BUSY / 延迟约束)。失败时若不回滚,
        // 池化连接会一直挂着写事务、永久持有写锁。
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE parent (id TEXT PRIMARY KEY);
             CREATE TABLE child (pid TEXT REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);",
        )
        .unwrap();

        let result = in_savepoint(&conn, |c| {
            c.execute("INSERT INTO child VALUES ('missing')", [])?;
            Ok(())
        });
        assert!(result.is_err(), "延迟外键违例应让 RELEASE 失败");
        assert!(
            conn.is_autocommit(),
            "RELEASE 失败后连接必须回到 autocommit"
        );
        let children: i64 = conn
            .query_row("SELECT COUNT(*) FROM child", [], |r| r.get(0))
            .unwrap();
        assert_eq!(children, 0, "失败的写入必须回滚");
        conn.execute("INSERT INTO parent VALUES ('p')", [])
            .expect("后续写入应成功");
    }

    #[test]
    fn in_savepoint_statement_failure_leaves_autocommit_and_allows_writes() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (id TEXT PRIMARY KEY);")
            .unwrap();
        let result = in_savepoint(&conn, |c| {
            c.execute("INSERT INTO t VALUES ('a')", [])?;
            c.execute("INSERT INTO t VALUES ('a')", [])?;
            Ok(())
        });
        assert!(result.is_err());
        assert!(conn.is_autocommit());
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        conn.execute("INSERT INTO t VALUES ('b')", [])
            .expect("后续写入应成功");
    }
}
