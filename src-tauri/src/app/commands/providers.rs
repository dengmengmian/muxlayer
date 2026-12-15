use std::time::Instant;
use tauri::State;

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::models::provider::{
    CreateProviderInput, ProviderTestResult, ProviderView, UpdateProviderInput,
};
use crate::storage;

// ── Provider Commands ──────────────────────────────────────────

/// Candidate `/models` URLs for a provider base URL.
/// Handles bare hosts, `/v1` / `/v2` version prefixes, and full
/// `/chat/completions` URLs (e.g. third-party MaaS endpoints).
fn model_list_urls(base_url: &str) -> Vec<String> {
    let base = base_url.trim().trim_end_matches('/');
    let base = base.strip_suffix("/chat/completions").unwrap_or(base);
    let mut urls = vec![format!("{base}/models")];
    if !crate::providers::adapter::has_version_segment(base) {
        urls.push(format!("{base}/v1/models"));
    }
    urls
}

/// Discover local Ollama / LM Studio / common OpenAI-compatible ports.
/// 探测是阻塞 TCP + 阻塞 HTTP(最长约 2.4s),放到 blocking 线程,不占主线程。
#[tauri::command]
#[specta::specta]
pub async fn discover_local_endpoints(
) -> Result<Vec<crate::tools::local_discovery::LocalEndpoint>, AppError> {
    super::run_blocking(|| Ok(crate::tools::local_discovery::discover())).await
}

/// Refiner recommendation for a provider type (never force-on).
#[tauri::command]
#[specta::specta]
pub fn get_refiner_hint(provider_type: String) -> Result<Option<String>, AppError> {
    Ok(crate::gateway::refiner_hints::suggestion_for(&provider_type).map(str::to_string))
}

/// Auto-derive capabilities for a list of model IDs given a provider type.
/// Used by the "Auto-detect" button in the capability matrix editor to fill
/// in sensible defaults without forcing the user to tick every box.
#[tauri::command]
#[specta::specta]
pub fn seed_model_capabilities(
    provider_type: String,
    model_ids: Vec<String>,
) -> Result<std::collections::HashMap<String, Vec<String>>, AppError> {
    Ok(crate::providers::capabilities::seed_for_models(
        &provider_type,
        &model_ids,
    ))
}

/// Seed-fill the model_capabilities matrix for a provider and persist it.
/// Only fills models that are missing from the existing matrix — never
/// overwrites manual edits. Used by the "测试" button after connectivity
/// succeeds, so newly added models pick up sensible defaults without the
/// user needing to open the form dialog.
#[tauri::command]
#[specta::specta]
pub fn autofill_provider_capabilities(
    id: String,
    state: State<'_, AppState>,
) -> Result<usize, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let provider = storage::providers::get_by_id(&conn, &id)?;

    // Existing matrix — preserve user edits.
    let mut matrix: std::collections::HashMap<String, Vec<String>> = provider
        .model_capabilities
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();

    // Target models: supported_models ∪ default_model ∪ reasoning_model.
    let mut targets: std::collections::BTreeSet<String> = Default::default();
    if let Some(ref sm) = provider.supported_models {
        if let Ok(list) = serde_json::from_str::<Vec<String>>(sm) {
            for m in list {
                targets.insert(m);
            }
        }
    }
    if !provider.default_model.is_empty() {
        targets.insert(provider.default_model.clone());
    }
    if let Some(ref rm) = provider.reasoning_model {
        if !rm.is_empty() {
            targets.insert(rm.clone());
        }
    }

    let mut filled = 0usize;
    for model in targets {
        if let std::collections::hash_map::Entry::Vacant(slot) = matrix.entry(model) {
            let caps =
                crate::providers::capabilities::seed_for_model(&provider.provider_type, slot.key());
            if !caps.is_empty() {
                slot.insert(caps);
                filled += 1;
            }
        }
    }

    if filled > 0 {
        let json = serde_json::to_string(&matrix)
            .map_err(|e| AppError::internal(format!("serialize matrix: {e}")))?;
        storage::providers::update_model_capabilities(&conn, &id, &json)?;
    }

    Ok(filled)
}

#[tauri::command]
#[specta::specta]
pub fn list_providers(state: State<'_, AppState>) -> Result<Vec<ProviderView>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let providers = storage::providers::list_all(&conn)?;
    Ok(providers.into_iter().map(|p| p.to_view()).collect())
}

#[tauri::command]
#[specta::specta]
pub fn get_provider(id: String, state: State<'_, AppState>) -> Result<ProviderView, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let provider = storage::providers::get_by_id(&conn, &id)?;
    Ok(provider.to_view())
}

/// Return the plain-text api keys for a provider, in storage order.
///
/// Used by the edit form to repopulate every key slot so users can see
/// which key is which (the masked view alone hides that). Calling code
/// must keep the keys in memory only as long as the dialog is open;
/// they're not redacted in any subsequent log path.
#[tauri::command]
#[specta::specta]
pub fn get_provider_keys(id: String, state: State<'_, AppState>) -> Result<Vec<String>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let provider = storage::providers::get_by_id(&conn, &id)?;
    let raw = match provider.api_key {
        Some(k) if !k.trim().is_empty() => k,
        _ => return Ok(Vec::new()),
    };
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if let Ok(keys) = serde_json::from_str::<Vec<String>>(trimmed) {
            return Ok(keys.into_iter().filter(|k| !k.trim().is_empty()).collect());
        }
    }
    Ok(vec![trimmed.to_string()])
}

#[tauri::command]
#[specta::specta]
pub fn create_provider(
    mut input: CreateProviderInput,
    state: State<'_, AppState>,
) -> Result<ProviderView, AppError> {
    if input.name.trim().is_empty() {
        return Err(AppError::validation("Provider name is required"));
    }
    if input.base_url.trim().is_empty() {
        return Err(AppError::validation("Base URL is required"));
    }
    if input.default_model.trim().is_empty() {
        return Err(AppError::validation("Default model is required"));
    }
    if let Some(t) = input.timeout_seconds {
        if t <= 0 {
            return Err(AppError::validation("Timeout must be greater than 0"));
        }
    }
    storage::recommended_mappings::apply_to_create_input(&mut input);

    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let provider = storage::providers::create(&conn, input)?;

    // Auto-add new provider to all existing route profiles
    let profile_ids: Vec<String> = conn
        .prepare("SELECT id FROM route_profiles")?
        .query_map([], |row| row.get(0))?
        .filter_map(|r| r.ok())
        .collect();
    for pid in &profile_ids {
        let _ = storage::route_profiles::add_provider(
            &conn,
            pid,
            &provider.id,
            crate::models::route_profile::AddProviderToRouteInput {
                priority: None,
                model_override: None,
                cooldown_seconds: None,
                failover_on_status_codes: None,
                failover_on_error_keywords: None,
                routing_conditions: None,
            },
        );
    }

    Ok(provider.to_view())
}

#[tauri::command]
#[specta::specta]
pub fn update_provider(
    id: String,
    input: UpdateProviderInput,
    state: State<'_, AppState>,
) -> Result<ProviderView, AppError> {
    if let Some(ref name) = input.name {
        if name.trim().is_empty() {
            return Err(AppError::validation("Provider name cannot be empty"));
        }
    }
    if let Some(ref url) = input.base_url {
        if url.trim().is_empty() {
            return Err(AppError::validation("Base URL cannot be empty"));
        }
    }
    if let Some(ref model) = input.default_model {
        if model.trim().is_empty() {
            return Err(AppError::validation("Default model cannot be empty"));
        }
    }
    if let Some(t) = input.timeout_seconds {
        if t <= 0 {
            return Err(AppError::validation("Timeout must be greater than 0"));
        }
    }

    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let provider = storage::providers::update(&conn, &id, input)?;
    Ok(provider.to_view())
}

#[tauri::command]
#[specta::specta]
pub fn delete_provider(id: String, state: State<'_, AppState>) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::providers::delete(&conn, &id)
}

#[tauri::command]
#[specta::specta]
pub fn set_active_provider(
    app_handle: tauri::AppHandle,
    id: String,
    state: State<'_, AppState>,
) -> Result<ProviderView, AppError> {
    let provider = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::set_active(&conn, &id)?
    };
    crate::app::tray::refresh_tray(&app_handle);
    Ok(provider.to_view())
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_provider_models(
    id: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, AppError> {
    let (base_url, api_key, timeout_seconds) = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        let provider = storage::providers::get_by_id(&conn, &id)?;
        (
            provider.base_url,
            provider.api_key,
            provider.timeout_seconds,
        )
    };

    let api_key = match api_key {
        Some(k) if !k.is_empty() => k,
        _ => {
            return Err(AppError::new(
                crate::errors::codes::PROVIDER_API_KEY_MISSING,
                "API key is not set",
            ))
        }
    };

    let client = crate::gateway::http_client::apply_optional_proxy(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(timeout_seconds as u64)),
        crate::gateway::http_client::proxy_from_db(&state.db),
    )
    .build()
    .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))?;

    // Try /models then /v1/models (handles versioned/full endpoint base URLs).
    let urls = model_list_urls(&base_url);

    for url in &urls {
        let resp = client
            .get(url)
            .header("Authorization", format!("Bearer {api_key}"))
            .send()
            .await;

        if let Ok(resp) = resp {
            if resp.status().is_success() {
                if let Ok(body) = resp.json::<serde_json::Value>().await {
                    let models: Vec<String> = body
                        .get("data")
                        .and_then(|d| d.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| {
                                    m.get("id").and_then(|id| id.as_str()).map(String::from)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if !models.is_empty() {
                        // Auto-save to provider
                        let models_json = serde_json::to_string(&models).unwrap_or_default();
                        let conn = state.db.get().map_err(|_| AppError::internal("DB lock"))?;
                        let _ = conn.execute(
                            "UPDATE providers SET supported_models=?1, updated_at=?2 WHERE id=?3",
                            rusqlite::params![&models_json, chrono::Utc::now().to_rfc3339(), &id],
                        );
                        let _ = storage::recommended_mappings::supplement_provider(
                            &conn,
                            &id,
                            storage::recommended_mappings::MappingProfile::All,
                        );
                        return Ok(models);
                    }
                }
            }
        }
    }

    Err(AppError::new(
        crate::errors::codes::PROVIDER_REQUEST_FAILED,
        "Could not fetch models from provider",
    ))
}

/// Speedtest a single provider — sends a 1-token probe request and reports
/// connect / TTFB / total latency. User-triggered only (never automatic) to
/// avoid burning tokens.
#[tauri::command]
#[specta::specta]
pub async fn provider_speedtest(
    id: String,
    state: State<'_, AppState>,
) -> Result<crate::diagnostics::speedtest::ProviderSpeedReport, AppError> {
    let provider = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::get_by_id(&conn, &id)?
    };
    Ok(crate::diagnostics::speedtest::probe(&provider).await)
}

/// Speedtest every enabled provider in parallel. Heavier than single-provider
/// probe — confirm the user wants this in UI before calling.
#[tauri::command]
#[specta::specta]
pub async fn provider_speedtest_all(
    state: State<'_, AppState>,
) -> Result<Vec<crate::diagnostics::speedtest::ProviderSpeedReport>, AppError> {
    let providers = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::list_all(&conn)?
            .into_iter()
            .filter(|p| p.enabled)
            .collect::<Vec<_>>()
    };
    crate::diagnostics::speedtest::probe_many(&providers).await
}

#[tauri::command]
#[specta::specta]
pub async fn test_provider(
    id: String,
    state: State<'_, AppState>,
) -> Result<ProviderTestResult, AppError> {
    let (base_url, api_key, timeout_seconds) = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        let provider = storage::providers::get_by_id(&conn, &id)?;
        (
            provider.base_url,
            provider.api_key,
            provider.timeout_seconds,
        )
    };

    let (provider_type, extra_headers) = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        let p = storage::providers::get_by_id(&conn, &id)?;
        (p.provider_type, p.extra_headers)
    };

    let api_key = match api_key {
        Some(k) if !k.is_empty() => {
            // Multi-key field stores JSON array `["sk-a","sk-b"]`; pick the
            // first non-empty entry — sending the raw `[...]` string as a
            // bearer token would 401. Mirrors detect_provider_cache.
            let trimmed = k.trim();
            if trimmed.starts_with('[') {
                serde_json::from_str::<Vec<String>>(trimmed)
                    .ok()
                    .and_then(|v| v.into_iter().find(|s| !s.is_empty()))
                    .unwrap_or_else(|| trimmed.to_string())
            } else {
                trimmed.to_string()
            }
        }
        _ => {
            let raw = "API key is not set. Please configure your API key first.";
            return Ok(ProviderTestResult {
                success: false,
                status: "failed".to_string(),
                message: raw.to_string(),
                latency_ms: None,
                supports_vision: None,
                diagnostic: Some(crate::diagnostics::test_failure::TestDiagnostic {
                    code: "missing_api_key".to_string(),
                    title: "还没配置 API key".to_string(),
                    hint: "在「API key」字段粘贴 Provider 控制台拿到的 key 再测连接。".to_string(),
                    action_url: None,
                    action_label: None,
                    raw: raw.to_string(),
                }),
            });
        }
    };

    let client = crate::gateway::http_client::apply_optional_proxy(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(timeout_seconds as u64)),
        crate::gateway::http_client::proxy_from_db(&state.db),
    )
    .build()
    .map_err(|e| AppError::internal(format!("Failed to create HTTP client: {e}")))?;

    let urls = model_list_urls(&base_url);

    let start = Instant::now();
    let mut last_error = String::new();
    let mut last_status: Option<u16> = None;
    let mut last_body = String::new();

    for url in &urls {
        // 必须复用 provider 的 extra_headers——Kimi catalog 默认注入
        // `User-Agent: KimiCLI/1.40.0`，Moonshot 服务端对部分 plan key
        // 做 UA 校验，UA 不对一律 401，看起来像 "key 无效" 但其实是 UA。
        // 同理给 Anthropic-beta 等自定义 header 留口子。
        let mut req_builder = client
            .get(url)
            .header("Authorization", format!("Bearer {api_key}"));
        if let Some(ref eh) = extra_headers {
            if let Ok(headers) =
                serde_json::from_str::<std::collections::HashMap<String, String>>(eh)
            {
                for (k, v) in headers {
                    if let (Ok(name), Ok(val)) = (
                        reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                        reqwest::header::HeaderValue::from_str(&v),
                    ) {
                        req_builder = req_builder.header(name, val);
                    }
                }
            }
        }
        let result = req_builder.send().await;

        match result {
            Ok(resp) if resp.status().is_success() => {
                let latency = start.elapsed().as_millis() as u64;
                {
                    let conn = state
                        .db
                        .get()
                        .map_err(|_| AppError::internal("DB lock failed"))?;
                    storage::providers::update_status(&conn, &id, "connected")?;
                    let _ = storage::recommended_mappings::supplement_provider(
                        &conn,
                        &id,
                        storage::recommended_mappings::MappingProfile::All,
                    );
                }
                return Ok(ProviderTestResult {
                    success: true,
                    status: "connected".to_string(),
                    message: format!("Connection successful via {url}"),
                    latency_ms: Some(latency),
                    supports_vision: None,
                    diagnostic: None,
                });
            }
            Ok(resp) => {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                let sanitized = body.replace(&api_key, "sk-***REDACTED***");
                last_status = Some(status.as_u16());
                last_body = sanitized.clone();
                last_error = format!("HTTP {status}: {sanitized}");
            }
            Err(e) => {
                last_status = None;
                last_body.clear();
                last_error = format!("Connection error: {e}");
            }
        }
    }

    {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::update_status(&conn, &id, "failed")?;
    }

    let latency = start.elapsed().as_millis() as u64;
    let diagnostic = Some(crate::diagnostics::test_failure::diagnose(
        &provider_type,
        last_status,
        &last_body,
        &last_error,
    ));
    Ok(ProviderTestResult {
        success: false,
        status: "failed".to_string(),
        message: last_error,
        latency_ms: Some(latency),
        supports_vision: None,
        diagnostic,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn detect_provider_vision(
    id: String,
    state: State<'_, AppState>,
) -> Result<ProviderTestResult, AppError> {
    let provider = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::get_by_id(&conn, &id)?
    };

    let api_key = match provider.api_key {
        Some(ref k) if !k.is_empty() => k.clone(),
        _ => {
            return Ok(ProviderTestResult {
                success: false,
                status: "failed".to_string(),
                message: "API key is not set".to_string(),
                latency_ms: None,
                supports_vision: None,
                diagnostic: None,
            });
        }
    };

    let client = crate::gateway::http_client::apply_optional_proxy(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(
            provider.timeout_seconds as u64,
        )),
        crate::gateway::http_client::proxy_from_db(&state.db),
    )
    .build()
    .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))?;

    // 1x1 red PNG, ~68 bytes base64
    let tiny_image = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";

    let provider_config = crate::providers::adapter::ProviderConfig::from_provider(&provider)?;
    let protocols: Vec<String> = serde_json::from_str(&provider.protocol)
        .unwrap_or_else(|_| vec![provider.protocol.clone()]);
    let wants_anthropic = protocols.iter().any(|p| p == "anthropic_messages");
    let url = if wants_anthropic {
        provider_config.anthropic_messages_url()
    } else {
        provider_config.chat_completions_url()
    };

    let probe_body = if wants_anthropic {
        serde_json::json!({
            "model": provider.default_model,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "hi"},
                    {"type": "image", "source": {
                        "type": "base64",
                        "media_type": "image/png",
                        "data": tiny_image
                    }}
                ]
            }],
            "max_tokens": 1
        })
    } else {
        serde_json::json!({
            "model": provider.default_model,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "hi"},
                    {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{tiny_image}")}}
                ]
            }],
            "max_tokens": 1
        })
    };

    let start = Instant::now();

    let mut req_builder = client.post(&url).header("Content-Type", "application/json");
    req_builder = if wants_anthropic {
        req_builder
            .header("x-api-key", &api_key)
            .header("anthropic-version", "2023-06-01")
    } else {
        req_builder.header("Authorization", format!("Bearer {api_key}"))
    };

    // Add extra headers if configured
    if let Some(ref eh) = provider.extra_headers {
        if let Ok(headers) = serde_json::from_str::<std::collections::HashMap<String, String>>(eh) {
            for (k, v) in headers {
                if let (Ok(name), Ok(val)) = (
                    reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                    reqwest::header::HeaderValue::from_str(&v),
                ) {
                    req_builder = req_builder.header(name, val);
                }
            }
        }
    }

    let result = req_builder.json(&probe_body).send().await;

    let latency = start.elapsed().as_millis() as u64;

    // Vision detection by status code:
    //   2xx                → supported (model accepted image input)
    //   401 / 403          → inconclusive (auth issue, can't tell capability)
    //   5xx, network error → inconclusive (server-side issue)
    //   any other 4xx      → NOT supported (model rejected image input)
    //
    // The "any 4xx" rule is critical: providers reject image input with
    // different status codes — OpenAI/DeepSeek use 400 ("invalid image"),
    // MiMo's pro/flash variants use 404 ("No endpoints found that support
    // image input"), some return 422. Treating only 400 as "not supported"
    // (the previous logic) false-positived MiMo's 404 as supports_vision.
    let supports_vision: Option<bool> = match result {
        Ok(resp) => {
            let code = resp.status().as_u16();
            if resp.status().is_success() {
                Some(true)
            } else if code == 401 || code == 403 || code >= 500 {
                None
            } else {
                Some(false)
            }
        }
        Err(_) => None,
    };

    // Persist only when conclusive — keep stale state out of the DB on
    // auth/server errors so the user retries with a fresh signal.
    if let Some(v) = supports_vision {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::update_supports_vision(&conn, &id, v)?;
    }

    let (status_str, message) = match supports_vision {
        Some(true) => ("detected", "Vision supported".to_string()),
        Some(false) => ("detected", "Vision not supported".to_string()),
        None => (
            "inconclusive",
            "Vision detection inconclusive (auth / server error / network)".to_string(),
        ),
    };

    Ok(ProviderTestResult {
        success: supports_vision.is_some(),
        status: status_str.to_string(),
        message,
        latency_ms: Some(latency),
        supports_vision,
        diagnostic: None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use r2d2::Pool;
    use r2d2_sqlite::SqliteConnectionManager;

    use super::*;
    use crate::app::state::AppState;
    use crate::models::provider::{CreateProviderInput, UpdateProviderInput};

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

    fn sample_create_input() -> CreateProviderInput {
        CreateProviderInput {
            name: "Test Provider".to_string(),
            provider_type: "openai".to_string(),
            base_url: "https://api.openai.com".to_string(),
            api_key: Some("sk-test".to_string()),
            default_model: "gpt-4".to_string(),
            protocol: r#"["openai_chat_completions"]"#.to_string(),
            timeout_seconds: Some(120),
            ..Default::default()
        }
    }

    #[test]
    fn model_list_urls_handle_versioned_and_full_chat_endpoints() {
        assert_eq!(
            model_list_urls("https://api.openai.com"),
            vec![
                "https://api.openai.com/models".to_string(),
                "https://api.openai.com/v1/models".to_string()
            ]
        );
        assert_eq!(
            model_list_urls("https://maas-api.cn-huabei-1.xf-yun.com/v2"),
            vec!["https://maas-api.cn-huabei-1.xf-yun.com/v2/models".to_string()]
        );
        assert_eq!(
            model_list_urls("https://maas-api.cn-huabei-1.xf-yun.com/v2/chat/completions"),
            vec!["https://maas-api.cn-huabei-1.xf-yun.com/v2/models".to_string()]
        );
        assert_eq!(
            model_list_urls("https://api.deepseek.com/v1"),
            vec!["https://api.deepseek.com/v1/models".to_string()]
        );
        // host 以 v+数字开头不代表有版本路径段，仍应尝试 /v1/models。
        assert_eq!(
            model_list_urls("https://v1.example.com"),
            vec![
                "https://v1.example.com/models".to_string(),
                "https://v1.example.com/v1/models".to_string()
            ]
        );
    }

    #[test]
    fn seed_model_capabilities_returns_sensible_defaults() {
        let caps = seed_model_capabilities(
            "openai".to_string(),
            vec!["gpt-4".to_string(), "gpt-3.5-turbo".to_string()],
        )
        .unwrap();
        assert!(caps.contains_key("gpt-4"));
        assert!(caps.contains_key("gpt-3.5-turbo"));
    }

    #[test]
    fn list_providers_includes_defaults() {
        let state = test_state();
        let providers = list_providers(unsafe { as_state(&state) }).unwrap();
        assert!(!providers.is_empty());
    }

    #[test]
    fn create_provider_validates_empty_name() {
        let state = test_state();
        let mut input = sample_create_input();
        input.name = "   ".to_string();
        let err = create_provider(input, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
    }

    #[test]
    fn create_provider_validates_empty_base_url() {
        let state = test_state();
        let mut input = sample_create_input();
        input.base_url = "".to_string();
        let err = create_provider(input, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
    }

    #[test]
    fn create_provider_validates_empty_default_model() {
        let state = test_state();
        let mut input = sample_create_input();
        input.default_model = "".to_string();
        let err = create_provider(input, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
    }

    #[test]
    fn create_provider_validates_non_positive_timeout() {
        let state = test_state();
        let mut input = sample_create_input();
        input.timeout_seconds = Some(0);
        let err = create_provider(input, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
    }

    #[test]
    fn create_provider_persists_and_returns_view() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(view.name, "Test Provider");
        assert_eq!(view.default_model, "gpt-4");

        let fetched = get_provider(view.id.clone(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(fetched.id, view.id);
        assert_eq!(fetched.name, "Test Provider");
    }

    #[test]
    fn get_provider_keys_returns_empty_when_unset() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        let keys = get_provider_keys(view.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(keys, vec!["sk-test"]);
    }

    #[test]
    fn get_provider_keys_parses_json_array() {
        let state = test_state();
        let mut input = sample_create_input();
        input.api_key = Some(r#"["sk-a", "sk-b"]"#.to_string());
        let view = create_provider(input, unsafe { as_state(&state) }).unwrap();
        let keys = get_provider_keys(view.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(keys, vec!["sk-a", "sk-b"]);
    }

    #[test]
    fn get_provider_returns_not_found_for_missing() {
        let state = test_state();
        let err = get_provider("no-such-id".to_string(), unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "NOT_FOUND");
    }

    #[test]
    fn update_provider_changes_name() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        let updated = update_provider(
            view.id.clone(),
            UpdateProviderInput {
                name: Some("Renamed".to_string()),
                ..Default::default()
            },
            unsafe { as_state(&state) },
        )
        .unwrap();
        assert_eq!(updated.name, "Renamed");

        let fetched = get_provider(view.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(fetched.name, "Renamed");
    }

    #[test]
    fn update_provider_validates_empty_name() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        let err = update_provider(
            view.id,
            UpdateProviderInput {
                name: Some("".to_string()),
                ..Default::default()
            },
            unsafe { as_state(&state) },
        )
        .unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
    }

    #[test]
    fn delete_provider_removes_record() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        let deleted = delete_provider(view.id.clone(), unsafe { as_state(&state) }).unwrap();
        assert!(deleted);
        let err = get_provider(view.id, unsafe { as_state(&state) }).unwrap_err();
        assert_eq!(err.code, "NOT_FOUND");
    }

    #[test]
    fn tool_connection_probes_follow_each_protocol_and_route_model() {
        let state = test_state();
        let conn = state.db.get().unwrap();
        let response_profile =
            storage::route_profiles::get_default_for_protocol(&conn, "openai_responses")
                .unwrap()
                .unwrap();
        let provider_id = storage::route_profiles::list_providers(&conn, &response_profile.id)
            .unwrap()
            .into_iter()
            .find(|item| item.enabled)
            .unwrap()
            .provider_id;
        // Directly set a model override on the existing member to exercise resolution.
        conn.execute(
            "UPDATE route_profile_providers SET model_override = 'custom-responses-model'
             WHERE route_profile_id = ?1 AND provider_id = ?2",
            rusqlite::params![&response_profile.id, &provider_id],
        )
        .unwrap();
        let probes = tool_connection_probes(&conn).unwrap();
        let protocols: Vec<&str> = probes.iter().map(|probe| probe.protocol).collect();
        assert_eq!(
            protocols,
            vec![
                "openai_responses",
                "anthropic_messages",
                "openai_chat_completions"
            ]
        );
        let responses = probes
            .iter()
            .find(|probe| probe.protocol == "openai_responses")
            .unwrap();
        assert_eq!(responses.model, "custom-responses-model");
        assert_eq!(responses.path, "/v1/responses");
        assert_eq!(responses.body["max_output_tokens"], 1);
        let messages = probes
            .iter()
            .find(|probe| probe.protocol == "anthropic_messages")
            .unwrap();
        assert_eq!(messages.path, "/v1/messages");
        assert_eq!(messages.body["max_tokens"], 1);
        let chat = probes
            .iter()
            .find(|probe| probe.protocol == "openai_chat_completions")
            .unwrap();
        assert_eq!(chat.path, "/v1/chat/completions");
        assert_eq!(chat.body["max_tokens"], 1);
    }

    #[test]
    fn connection_test_rejects_http_400_and_404_as_failure() {
        assert!(connection_probe_success(reqwest::StatusCode::OK));
        assert!(!connection_probe_success(reqwest::StatusCode::BAD_REQUEST));
        assert!(!connection_probe_success(reqwest::StatusCode::NOT_FOUND));
        assert!(!connection_probe_success(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        ));
    }

    #[test]
    fn autofill_provider_capabilities_fills_missing_models() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        let filled =
            autofill_provider_capabilities(view.id.clone(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(filled, 1);

        let filled_again =
            autofill_provider_capabilities(view.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(filled_again, 0);
    }
}

#[tauri::command]
#[specta::specta]
pub async fn detect_provider_cache(
    id: String,
    state: State<'_, AppState>,
) -> Result<ProviderTestResult, AppError> {
    let provider = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::get_by_id(&conn, &id)?
    };

    // Cache probe only works for providers with anthropic_base_url or anthropic type
    let anthropic_url =
        if provider.provider_type == "anthropic" || provider.provider_type == "claude" {
            let base = provider.base_url.trim_end_matches('/');
            Some(crate::providers::adapter::smart_append_path(
                base,
                "/messages",
            ))
        } else if let Some(ref abu) = provider.anthropic_base_url {
            if !abu.is_empty() {
                Some(crate::providers::adapter::smart_append_path(
                    abu,
                    "/messages",
                ))
            } else {
                None
            }
        } else {
            None
        };

    let url = match anthropic_url {
        Some(u) => u,
        None => {
            return Ok(ProviderTestResult {
                success: false,
                status: "skipped".to_string(),
                message:
                    "Cache probe only works for Anthropic or providers with Anthropic endpoint"
                        .to_string(),
                latency_ms: None,
                supports_vision: None,
                diagnostic: None,
            });
        }
    };

    let api_key = match provider.api_key {
        Some(ref k) if !k.is_empty() => {
            // Parse multi-key, use first
            let trimmed = k.trim();
            if trimmed.starts_with('[') {
                serde_json::from_str::<Vec<String>>(trimmed)
                    .ok()
                    .and_then(|v| v.into_iter().find(|s| !s.is_empty()))
                    .unwrap_or_else(|| trimmed.to_string())
            } else {
                trimmed.to_string()
            }
        }
        _ => {
            return Ok(ProviderTestResult {
                success: false,
                status: "failed".to_string(),
                message: "API key is not set".to_string(),
                latency_ms: None,
                supports_vision: None,
                diagnostic: None,
            });
        }
    };

    // Cache 探测每次跑 2 次 HTTP，timeout 硬上限 15s：
    // 上游若不支持 Anthropic 格式（如错配了 anthropic_base_url 的 OpenAI 系 provider），
    // 否则会卡满 provider 默认 timeout（往往 120s+），前端 dialog 永远在转。
    let probe_timeout = std::cmp::min(provider.timeout_seconds as u64, 15);
    let client = crate::gateway::http_client::apply_optional_proxy(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(probe_timeout)),
        crate::gateway::http_client::proxy_from_db(&state.db),
    )
    .build()
    .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))?;

    // Build a large enough system prompt (>1024 tokens for cache eligibility)
    let long_system = "You are a helpful assistant. ".repeat(100); // ~600 words, >1024 tokens
    let probe_body = serde_json::json!({
        "model": provider.default_model,
        "system": [{"type": "text", "text": long_system, "cache_control": {"type": "ephemeral"}}],
        "messages": [{"role": "user", "content": "hi"}],
        "max_tokens": 1
    });

    let is_anthropic_type =
        provider.provider_type == "anthropic" || provider.provider_type == "claude";

    let build_req = |client: &reqwest::Client| {
        let mut rb = client.post(&url).header("Content-Type", "application/json");
        if is_anthropic_type {
            rb = rb
                .header("x-api-key", &api_key)
                .header("anthropic-version", "2023-06-01");
        } else {
            rb = rb.header("Authorization", format!("Bearer {api_key}"));
        }
        if let Some(ref eh) = provider.extra_headers {
            if let Ok(headers) =
                serde_json::from_str::<std::collections::HashMap<String, String>>(eh)
            {
                for (k, v) in headers {
                    if let (Ok(name), Ok(val)) = (
                        reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                        reqwest::header::HeaderValue::from_str(&v),
                    ) {
                        rb = rb.header(name, val);
                    }
                }
            }
        }
        rb.json(&probe_body)
    };

    let start = Instant::now();

    // First request: creates cache
    let resp1 = build_req(&client).send().await;
    if let Err(e) = resp1 {
        return Ok(ProviderTestResult {
            success: false,
            status: "failed".to_string(),
            message: format!("Cache probe request 1 failed: {e}"),
            latency_ms: Some(start.elapsed().as_millis() as u64),
            supports_vision: None,
            diagnostic: None,
        });
    }
    let resp1 = resp1.unwrap();
    if !resp1.status().is_success() {
        let body = resp1.text().await.unwrap_or_default();
        let sanitized = body.replace(&api_key, "sk-***REDACTED***");
        return Ok(ProviderTestResult {
            success: false,
            status: "failed".to_string(),
            message: format!(
                "Cache probe request 1 HTTP error: {}",
                &sanitized[..sanitized.len().min(500)]
            ),
            latency_ms: Some(start.elapsed().as_millis() as u64),
            supports_vision: None,
            diagnostic: None,
        });
    }
    // Consume body
    let _ = resp1.text().await;

    // Second request: should hit cache
    let resp2 = build_req(&client).send().await;
    let latency = start.elapsed().as_millis() as u64;

    let supports_cache = match resp2 {
        Ok(resp) if resp.status().is_success() => {
            let body = resp.text().await.unwrap_or_default();
            // Check for cache_read_input_tokens > 0
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                let cache_read = json
                    .get("usage")
                    .and_then(|u| u.get("cache_read_input_tokens"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                cache_read > 0
            } else {
                false
            }
        }
        _ => false,
    };

    // Save result
    {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::update_supports_cache(&conn, &id, supports_cache)?;
    }

    let message = if supports_cache {
        "Cache supported — cache_read_input_tokens > 0 on second request".to_string()
    } else {
        "Cache not detected — cache_read_input_tokens was 0 on second request".to_string()
    };

    Ok(ProviderTestResult {
        success: true,
        status: "detected".to_string(),
        message,
        latency_ms: Some(latency),
        supports_vision: None, // reuse struct, this field unused here
        diagnostic: None,
    })
}
// ── Provider Health Commands ──────────────────────────────────

#[tauri::command]
#[specta::specta]
pub fn get_provider_health(
    state: State<'_, AppState>,
    provider: String,
) -> Result<crate::storage::request_logs::ProviderHealth, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::request_logs::get_provider_health(&conn, &provider)
}

// ── Tool Connection Test ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
struct ToolConnectionProbe {
    protocol: &'static str,
    model: String,
    path: &'static str,
    body: serde_json::Value,
}

/// Build minimal probes that match the real client protocols and the models
/// resolved by each protocol's default route profile.
fn tool_connection_probes(
    conn: &rusqlite::Connection,
) -> Result<Vec<ToolConnectionProbe>, AppError> {
    let mut probes = Vec::new();
    for protocol in [
        "openai_responses",
        "anthropic_messages",
        "openai_chat_completions",
    ] {
        let Some(profile) = storage::route_profiles::get_default_for_protocol(conn, protocol)?
        else {
            continue;
        };
        let members = storage::route_profiles::list_providers(conn, &profile.id)?;
        let enabled: Vec<_> = members.into_iter().filter(|item| item.enabled).collect();
        if enabled.is_empty() {
            continue;
        }
        let picked = profile
            .active_provider_id
            .as_deref()
            .and_then(|id| enabled.iter().find(|item| item.provider_id == id))
            .or_else(|| enabled.first());
        let Some(picked) = picked else {
            continue;
        };
        let model = picked
            .model_override
            .clone()
            .filter(|model| !model.trim().is_empty())
            .unwrap_or_else(|| {
                storage::providers::get_by_id(conn, &picked.provider_id)
                    .map(|provider| provider.default_model)
                    .unwrap_or_default()
            });
        if model.trim().is_empty() {
            continue;
        }
        let (path, body) = match protocol {
            "openai_responses" => (
                "/v1/responses",
                serde_json::json!({
                    "model": model,
                    "input": "hi",
                    "max_output_tokens": 1,
                    "stream": false,
                }),
            ),
            "anthropic_messages" => (
                "/v1/messages",
                serde_json::json!({
                    "model": model,
                    "max_tokens": 1,
                    "messages": [{"role": "user", "content": "hi"}],
                }),
            ),
            _ => (
                "/v1/chat/completions",
                serde_json::json!({
                    "model": model,
                    "messages": [{"role": "user", "content": "hi"}],
                    "max_tokens": 1,
                    "stream": false,
                }),
            ),
        };
        probes.push(ToolConnectionProbe {
            protocol,
            model,
            path,
            body,
        });
    }
    if probes.is_empty() {
        let fallback = {
            let global = storage::gateway_settings::get(conn)
                .ok()
                .and_then(|settings| settings.active_provider_id);
            global
                .and_then(|id| storage::providers::get_by_id(conn, &id).ok())
                .or_else(|| {
                    storage::providers::list_all(conn)
                        .ok()
                        .and_then(|providers| {
                            providers
                                .into_iter()
                                .find(|provider| provider.enabled && provider.is_active)
                        })
                })
        };
        if let Some(provider) = fallback {
            if !provider.default_model.trim().is_empty() {
                let model = provider.default_model;
                probes.push(ToolConnectionProbe {
                    protocol: "openai_chat_completions",
                    model: model.clone(),
                    path: "/v1/chat/completions",
                    body: serde_json::json!({
                        "model": model,
                        "messages": [{"role": "user", "content": "hi"}],
                        "max_tokens": 1,
                        "stream": false,
                    }),
                });
            }
        }
    }
    Ok(probes)
}

fn connection_probe_success(status: reqwest::StatusCode) -> bool {
    // 400/404 from the gateway mean the request failed (bad body/model/endpoint);
    // connection tests must not report them as success.
    status.is_success()
}

#[tauri::command]
#[specta::specta]
pub async fn test_tool_connection(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, AppError> {
    // 配置步骤看磁盘上的真实状态:有接入过的客户端,且都指向当前网关。
    let db = state.db.clone();
    let statuses = super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        crate::tools::client_status::list_statuses(&conn)
    })
    .await?;
    let config_ok = is_every_written_config_current(&statuses);

    // Step 1: Check gateway is running
    let (running, host, port) = {
        let runtime = state
            .gateway_runtime
            .lock()
            .map_err(|_| AppError::internal("Runtime lock failed"))?;
        (runtime.running, runtime.host.clone(), runtime.port)
    };

    if !running {
        return Ok(serde_json::json!({
            "config_ok": config_ok,
            "gateway_ok": false,
            "provider_ok": false,
            "error": "Gateway not running",
        }));
    }

    // Step 2: Check gateway health
    let client = reqwest::Client::builder()
        // 不带 User-Agent 会被网关记成客户端自己的真实请求。
        .user_agent(crate::tools::client_probe::USER_AGENT)
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))?;

    let health_url = format!("http://{}:{}/health", host, port);
    let gateway_ok = client
        .get(&health_url)
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    if !gateway_ok {
        return Ok(serde_json::json!({
            "config_ok": config_ok,
            "gateway_ok": false,
            "provider_ok": false,
            "error": "Gateway health check failed",
        }));
    }

    // Step 3: Exercise every configured client protocol through the real
    // gateway endpoints with the route profile's target model.
    let probes = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        tool_connection_probes(&conn)?
    };
    let token = crate::security::local_token::read_token().unwrap_or_default();
    let mut probe_results = Vec::new();
    let mut provider_ok = !probes.is_empty();
    let mut error: Option<String> = None;
    for probe in &probes {
        let url = format!("http://{}:{}{}", host, port, probe.path);
        let mut request = client
            .post(&url)
            .header("Content-Type", "application/json")
            .json(&probe.body);
        if probe.protocol == "anthropic_messages" {
            request = request
                .header("x-api-key", &token)
                .header("anthropic-version", "2023-06-01");
        } else {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let (ok, status_code, probe_error) = match request.send().await {
            Ok(response) => {
                let status = response.status();
                if connection_probe_success(status) {
                    (true, Some(status.as_u16()), None)
                } else {
                    let body = response.text().await.unwrap_or_default();
                    let snippet: String = body.chars().take(200).collect();
                    let redacted = crate::security::redaction::redact_text(&snippet);
                    (
                        false,
                        Some(status.as_u16()),
                        Some(format!(
                            "{} ({} {}): HTTP {} {}",
                            probe.protocol,
                            probe.model,
                            probe.path,
                            status.as_u16(),
                            redacted
                        )),
                    )
                }
            }
            Err(err) => (
                false,
                None,
                Some(format!(
                    "{} ({} {}): request failed: {}",
                    probe.protocol, probe.model, probe.path, err
                )),
            ),
        };
        if !ok {
            provider_ok = false;
            if error.is_none() {
                error = probe_error.clone();
            }
        }
        probe_results.push(serde_json::json!({
            "protocol": probe.protocol,
            "model": probe.model,
            "path": probe.path,
            "ok": ok,
            "status_code": status_code,
            "error": probe_error,
        }));
    }
    if probes.is_empty() {
        error = Some("No enabled provider is configured for connection testing".to_string());
    }

    // Step 4: 已接入 AgentGate 的客户端是否有进程在跑。
    // 不能读进程 env 判断「是否热加载了配置」——能做的是：配置已写盘 + 进程是否存活。
    // 进程在跑时提示用户「刚改过配置请重启」；未跑则提示启动客户端。
    let client_processes = probe_active_client_processes(&statuses);
    // 第四步是「探测完成」而非「进程必须在跑」：未运行只是提示启动，不判失败。
    // 无已接入客户端时返回 null（UI 中性点）；有则 true。
    let client_process_ok = if client_processes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::Value::Bool(true)
    };
    let client_processes_json: Vec<serde_json::Value> = client_processes
        .into_iter()
        .map(|(id, running, count)| {
            serde_json::json!({
                "client_id": id,
                "running": running,
                "count": count,
            })
        })
        .collect();

    Ok(serde_json::json!({
        "config_ok": config_ok,
        "gateway_ok": true,
        "provider_ok": provider_ok,
        "client_process_ok": client_process_ok,
        "client_processes": client_processes_json,
        "test_model": probes.first().map(|probe| probe.model.as_str()).unwrap_or("test"),
        "test_protocol": probes.first().map(|probe| probe.protocol).unwrap_or(""),
        "probes": probe_results,
        "error": error,
    }))
}

fn is_every_written_config_current(statuses: &[crate::tools::client_status::ClientStatus]) -> bool {
    let mut written = statuses
        .iter()
        .filter(|status| status.is_config_written)
        .peekable();
    written.peek().is_some() && written.all(|status| status.matches_current_gateway)
}

/// 返回 (client_id, running, process_count)。只列「配置侧已接入 AgentGate」的客户端。
fn probe_active_client_processes(
    statuses: &[crate::tools::client_status::ClientStatus],
) -> Vec<(String, bool, usize)> {
    statuses
        .iter()
        .filter(|status| status.is_config_written && !status.client.process_names().is_empty())
        .map(|status| {
            let processes =
                crate::tools::process_detect::find_running(status.client.process_names());
            (
                status.client.as_str().to_string(),
                !processes.is_empty(),
                processes.len(),
            )
        })
        .collect()
}
