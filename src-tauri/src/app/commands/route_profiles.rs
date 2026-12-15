use tauri::State;

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::storage;

// ── Route Profile Commands ─────────────────────────────────────

#[tauri::command]
#[specta::specta]
pub fn list_route_profiles(
    state: State<'_, AppState>,
) -> Result<Vec<crate::models::route_profile::RouteProfileView>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_profiles::list_all(&conn)
}

#[tauri::command]
#[specta::specta]
pub fn get_route_profile(
    id: String,
    state: State<'_, AppState>,
) -> Result<crate::models::route_profile::RouteProfileDetail, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let providers = storage::route_profiles::list_providers(&conn, &id)?;
    let view = storage::route_primary::view(&conn, &id)?;
    Ok(crate::models::route_profile::RouteProfileDetail {
        profile: view,
        providers,
    })
}

#[tauri::command]
#[specta::specta]
pub fn create_route_profile(
    input: crate::models::route_profile::CreateRouteProfileInput,
    state: State<'_, AppState>,
) -> Result<crate::models::route_profile::RouteProfileView, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let profile = storage::route_profiles::create(&conn, input)?;
    storage::route_primary::view(&conn, &profile.id)
}

#[tauri::command]
#[specta::specta]
pub fn update_route_profile(
    id: String,
    input: crate::models::route_profile::UpdateRouteProfileInput,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<crate::models::route_profile::RouteProfileView, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let profile =
        storage::route_primary::with_version(&conn, &id, expected_version.as_deref(), |c| {
            storage::route_profiles::update(c, &id, input)
        })?;
    storage::route_primary::view(&conn, &profile.id)
}

#[tauri::command]
#[specta::specta]
pub fn delete_route_profile(
    id: String,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(&conn, &id, expected_version.as_deref(), |c| {
        storage::route_profiles::delete(c, &id)
    })
}

#[tauri::command]
#[specta::specta]
pub fn set_default_route_profile(
    id: String,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(&conn, &id, expected_version.as_deref(), |c| {
        storage::route_profiles::set_default(c, &id)
    })?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn set_route_profile_mode(
    id: String,
    mode: String,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(&conn, &id, expected_version.as_deref(), |c| {
        storage::route_profiles::update(
            c,
            &id,
            crate::models::route_profile::UpdateRouteProfileInput {
                mode: Some(mode),
                ..Default::default()
            },
        )
    })?;
    Ok(true)
}

/// 设置这条线路的首选(手动与故障转移模式都生效);不在线路里的供应商会加入。
#[tauri::command]
#[specta::specta]
pub fn set_route_active_provider(
    route_profile_id: String,
    provider_id: String,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(
        &conn,
        &route_profile_id,
        expected_version.as_deref(),
        |c| storage::route_primary::set_primary(c, &route_profile_id, &provider_id),
    )?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn add_provider_to_route(
    route_profile_id: String,
    provider_id: String,
    input: crate::models::route_profile::AddProviderToRouteInput,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(
        &conn,
        &route_profile_id,
        expected_version.as_deref(),
        |c| storage::route_profiles::add_provider(c, &route_profile_id, &provider_id, input),
    )?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn remove_provider_from_route(
    route_profile_id: String,
    provider_id: String,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(
        &conn,
        &route_profile_id,
        expected_version.as_deref(),
        |c| storage::route_profiles::remove_provider(c, &route_profile_id, &provider_id),
    )?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn reorder_route_providers(
    route_profile_id: String,
    provider_ids: Vec<String>,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(
        &conn,
        &route_profile_id,
        expected_version.as_deref(),
        |c| storage::route_profiles::reorder_providers(c, &route_profile_id, &provider_ids),
    )?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn update_route_provider_conditions(
    route_profile_id: String,
    provider_id: String,
    routing_conditions: Option<String>,
    expected_version: Option<String>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::with_version(
        &conn,
        &route_profile_id,
        expected_version.as_deref(),
        |c| {
            storage::route_profiles::update_provider_conditions(
                c,
                &route_profile_id,
                &provider_id,
                routing_conditions.as_deref(),
            )
        },
    )?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn preview_route_template(
    input: crate::storage::route_templates::RouteTemplateInput,
    state: State<'_, AppState>,
) -> Result<crate::storage::route_templates::RouteTemplatePreview, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::route_templates::preview(&conn, &input)
}

#[tauri::command]
#[specta::specta]
pub fn apply_route_template(
    input: crate::storage::route_templates::RouteTemplateInput,
    state: State<'_, AppState>,
) -> Result<crate::storage::route_templates::RouteTemplatePreview, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::route_templates::apply(&conn, &input)
}

#[tauri::command]
#[specta::specta]
pub fn rollback_route_template(
    profile_id: String,
    discard_changes: Option<bool>,
    state: State<'_, AppState>,
) -> Result<crate::storage::route_templates::RouteTemplateRollbackResult, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::route_templates::rollback(&conn, &profile_id, discard_changes.unwrap_or(false))
}

/// 可撤销的模板套用记录;没有可撤销的则为 null。
#[tauri::command]
#[specta::specta]
pub fn get_route_template_rollback(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<Option<crate::storage::route_templates::RouteTemplateRollback>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::route_templates::rollback_info(&conn, &profile_id)
}

/// 预览把供应商设为首选会影响哪些线路、从谁换到谁。`profile_ids` 为空表示全部线路。
/// 只读;用户选定后把要改的线路和版本交给 `apply_route_primary_change`。
#[tauri::command]
#[specta::specta]
pub fn preview_route_primary_change(
    provider_id: String,
    profile_ids: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> Result<Vec<crate::models::route_profile::RoutePrimaryChange>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::preview_change(
        &conn,
        &provider_id,
        profile_ids.as_deref().unwrap_or_default(),
    )
}

/// 执行预览过的首选变更。任何一条线路在预览后被改过,整批都不生效。
#[tauri::command]
#[specta::specta]
pub fn apply_route_primary_change(
    provider_id: String,
    targets: Vec<crate::models::route_profile::RouteProfileVersion>,
    state: State<'_, AppState>,
) -> Result<Vec<crate::models::route_profile::RouteProfileView>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::apply_change(&conn, &provider_id, &targets)
}

#[tauri::command]
#[specta::specta]
pub fn has_route_template_rollback(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::route_templates::has_rollback(&conn, &profile_id)
}

#[tauri::command]
#[specta::specta]
pub fn list_provider_runtime_status(
    state: State<'_, AppState>,
) -> Result<Vec<crate::models::route_profile::ProviderRuntimeStatus>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::provider_runtime_status::list_all(&conn)
}

#[tauri::command]
#[specta::specta]
pub fn reset_provider_runtime_status(
    provider_id: String,
    state: State<'_, AppState>,
) -> Result<crate::models::route_profile::ProviderRuntimeStatus, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::provider_runtime_status::reset(&conn, &provider_id)
}

#[tauri::command]
#[specta::specta]
pub fn reset_all_provider_runtime_status(state: State<'_, AppState>) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::provider_runtime_status::reset_all(&conn)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use r2d2::Pool;
    use r2d2_sqlite::SqliteConnectionManager;

    use super::*;
    use crate::app::state::AppState;
    use crate::models::provider::CreateProviderInput;
    use crate::models::route_profile::{
        AddProviderToRouteInput, CreateRouteProfileInput, UpdateRouteProfileInput,
    };
    use crate::storage;

    fn test_state() -> AppState {
        let manager = SqliteConnectionManager::memory();
        let pool = Pool::builder().max_size(1).build(manager).unwrap();
        {
            let conn = pool.get().unwrap();
            crate::storage::migrations::run_migrations(&conn).unwrap();
        }
        AppState {
            db: pool,
            gateway_runtime: Arc::new(Mutex::new(
                crate::models::gateway::GatewayRuntimeState::default(),
            )),
            wake: crate::wake::WakeManager::new(),
            pet_click_through: Arc::new(Mutex::new(false)),
        }
    }

    unsafe fn as_state<'r>(state: &'r AppState) -> tauri::State<'r, AppState> {
        std::mem::transmute(state)
    }

    fn create_test_provider(state: &AppState) -> String {
        let conn = state.db.get().unwrap();
        let provider = storage::providers::create(
            &conn,
            CreateProviderInput {
                name: "RouteTestProvider".to_string(),
                provider_type: "openai".to_string(),
                base_url: "https://api.openai.com".to_string(),
                api_key: Some("sk-test".to_string()),
                default_model: "gpt-4".to_string(),
                protocol: r#"["openai_chat_completions"]"#.to_string(),
                timeout_seconds: Some(120),
                ..Default::default()
            },
        )
        .unwrap();
        provider.id
    }

    fn create_test_profile(state: &AppState) -> crate::models::route_profile::RouteProfileView {
        create_route_profile(
            CreateRouteProfileInput {
                name: "TestProfile".to_string(),
                input_protocol: "openai_chat_completions".to_string(),
                mode: Some("manual".to_string()),
            },
            unsafe { as_state(state) },
        )
        .unwrap()
    }

    #[test]
    fn list_route_profiles_includes_defaults() {
        let state = test_state();
        let profiles = list_route_profiles(unsafe { as_state(&state) }).unwrap();
        assert!(!profiles.is_empty());
    }

    #[test]
    fn create_route_profile_persists() {
        let state = test_state();
        let profile = create_test_profile(&state);
        assert_eq!(profile.name, "TestProfile");
        assert_eq!(profile.input_protocol, "openai_chat_completions");
        assert_eq!(profile.mode, "manual");
    }

    #[test]
    fn get_route_profile_returns_profile_and_providers() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let detail = get_route_profile(profile.id.clone(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(detail.profile.id, profile.id);
        assert!(detail.providers.is_empty());
    }

    #[test]
    fn update_route_profile_changes_name() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let updated = update_route_profile(
            profile.id.clone(),
            UpdateRouteProfileInput {
                name: Some("Renamed".to_string()),
                mode: None,
                selection_strategy: None,
                enabled: None,
            },
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();
        assert_eq!(updated.name, "Renamed");

        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(detail.profile.name, "Renamed");
    }

    #[test]
    fn delete_route_profile_removes_non_default() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let deleted =
            delete_route_profile(profile.id.clone(), None, unsafe { as_state(&state) }).unwrap();
        assert!(deleted);
        let err = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "ROUTE_PROFILE_NOT_FOUND");
    }

    #[test]
    fn delete_route_profile_rejects_default() {
        let state = test_state();
        let profile = create_test_profile(&state);
        set_default_route_profile(profile.id.clone(), None, unsafe { as_state(&state) }).unwrap();
        let err = delete_route_profile(profile.id, None, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "ROUTE_PROFILE_DELETE_DEFAULT_FORBIDDEN");
    }

    #[test]
    fn set_default_route_profile_marks_default() {
        let state = test_state();
        let profile = create_test_profile(&state);
        set_default_route_profile(profile.id.clone(), None, unsafe { as_state(&state) }).unwrap();
        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert!(detail.profile.is_default);
    }

    #[test]
    fn edit_based_on_a_stale_version_is_rejected() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let rename = |name: &str, version: &str| {
            update_route_profile(
                profile.id.clone(),
                UpdateRouteProfileInput {
                    name: Some(name.into()),
                    ..Default::default()
                },
                Some(version.into()),
                unsafe { as_state(&state) },
            )
        };
        let renamed = rename("First", &profile.version).unwrap();
        let err = rename("Second", &profile.version).unwrap_err();
        assert_eq!(err.code, "ROUTE_PROFILE_VERSION_CONFLICT");
        assert_eq!(rename("Second", &renamed.version).unwrap().name, "Second");
    }

    #[test]
    fn set_route_profile_mode_updates_mode() {
        let state = test_state();
        let profile = create_test_profile(&state);
        set_route_profile_mode(profile.id.clone(), "failover".to_string(), None, unsafe {
            as_state(&state)
        })
        .unwrap();
        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(detail.profile.mode, "failover");
    }

    #[test]
    fn add_and_remove_provider_from_route() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let provider_id = create_test_provider(&state);

        add_provider_to_route(
            profile.id.clone(),
            provider_id.clone(),
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();

        let detail = get_route_profile(profile.id.clone(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(detail.providers.len(), 1);
        assert_eq!(detail.providers[0].provider_id, provider_id);

        remove_provider_from_route(profile.id.clone(), provider_id.clone(), None, unsafe {
            as_state(&state)
        })
        .unwrap();
        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert!(detail.providers.is_empty());
    }

    #[test]
    fn set_route_active_provider_syncs_provider() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let provider_id = create_test_provider(&state);

        add_provider_to_route(
            profile.id.clone(),
            provider_id.clone(),
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();

        set_route_active_provider(profile.id.clone(), provider_id.clone(), None, unsafe {
            as_state(&state)
        })
        .unwrap();

        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(detail.profile.active_provider_id, Some(provider_id));
    }

    #[test]
    fn reorder_route_providers_changes_priority() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let pid1 = create_test_provider(&state);
        let pid2 = create_test_provider(&state);

        add_provider_to_route(
            profile.id.clone(),
            pid1.clone(),
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();
        add_provider_to_route(
            profile.id.clone(),
            pid2.clone(),
            AddProviderToRouteInput {
                priority: Some(2),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();

        reorder_route_providers(
            profile.id.clone(),
            vec![pid2.clone(), pid1.clone()],
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();

        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(detail.providers[0].provider_id, pid2);
        assert_eq!(detail.providers[1].provider_id, pid1);
    }

    #[test]
    fn update_route_provider_conditions_persists() {
        let state = test_state();
        let profile = create_test_profile(&state);
        let provider_id = create_test_provider(&state);

        add_provider_to_route(
            profile.id.clone(),
            provider_id.clone(),
            AddProviderToRouteInput {
                priority: Some(1),
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();

        let cond = r#"{"has_images":true}"#;
        update_route_provider_conditions(
            profile.id.clone(),
            provider_id.clone(),
            Some(cond.to_string()),
            None,
            unsafe { as_state(&state) },
        )
        .unwrap();

        let detail = get_route_profile(profile.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(
            detail.providers[0].routing_conditions,
            Some(cond.to_string())
        );
    }

    #[test]
    fn reset_provider_runtime_status_resets_one() {
        let state = test_state();
        let provider_id = create_test_provider(&state);
        let status =
            reset_provider_runtime_status(provider_id.clone(), unsafe { as_state(&state) })
                .unwrap();
        assert_eq!(status.provider_id, provider_id);
        assert!(status.available);
    }

    #[test]
    fn reset_all_provider_runtime_status_clears_records() {
        let state = test_state();
        let provider_id = create_test_provider(&state);
        let _ = reset_provider_runtime_status(provider_id, unsafe { as_state(&state) }).unwrap();
        let before = list_provider_runtime_status(unsafe { as_state(&state) }).unwrap();
        assert!(!before.is_empty());

        reset_all_provider_runtime_status(unsafe { as_state(&state) }).unwrap();
        let after = list_provider_runtime_status(unsafe { as_state(&state) }).unwrap();
        assert!(after.iter().all(|s| s.consecutive_failures == 0));
    }
}
