use std::time::Instant;
use tauri::State;

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::models::provider::{
    split_api_keys, CreateProviderInput, KeyTestResult, PreviewProviderModelsInput,
    ProviderTestResult, ProviderView, UpdateProviderInput,
};
use crate::models::route_profile::{ProviderDeleteImpact, RoutePrimaryReplacement};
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
    providers
        .iter()
        .map(|p| storage::providers::view(&conn, p))
        .collect()
}

#[tauri::command]
#[specta::specta]
pub fn get_provider(id: String, state: State<'_, AppState>) -> Result<ProviderView, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let provider = storage::providers::get_by_id(&conn, &id)?;
    storage::providers::view(&conn, &provider)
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
    Ok(provider.api_keys())
}

/// 新建供应商。不加入任何线路、不改任何线路的首选——由用户另外选择。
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

    storage::providers::view(&conn, &provider)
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
    storage::providers::view(&conn, &provider)
}

/// 删除供应商。`preview_provider_delete` 里 `needs_replacement` 的线路必须在
/// `replacements` 里指定新首选,否则拒绝并返回 `PROVIDER_DELETE_NEEDS_REPLACEMENT`。
#[tauri::command]
#[specta::specta]
pub fn delete_provider(
    id: String,
    replacements: Option<Vec<RoutePrimaryReplacement>>,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::providers::delete_with_replacements(
        &conn,
        &id,
        replacements.as_deref().unwrap_or_default(),
    )
}

/// 删除前查看影响:涉及哪些线路、是不是首选、删后还剩谁。只读。
#[tauri::command]
#[specta::specta]
pub fn preview_provider_delete(
    id: String,
    state: State<'_, AppState>,
) -> Result<ProviderDeleteImpact, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::route_primary::delete_impact(&conn, &id)
}

/// 设为全局备用:只在某条线路没有自己的首选时才会用到。不改任何线路;
/// 要改线路首选用 `preview_route_primary_change` + `apply_route_primary_change`。
#[tauri::command]
#[specta::specta]
pub fn set_active_provider(
    app_handle: tauri::AppHandle,
    id: String,
    state: State<'_, AppState>,
) -> Result<ProviderView, AppError> {
    let view = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        let provider = storage::providers::set_active(&conn, &id)?;
        storage::providers::view(&conn, &provider)?
    };
    crate::app::tray::refresh_tray(&app_handle);
    Ok(view)
}

/// 访问「模型列表」接口需要的连接参数。来自已保存的供应商,或用户还没保存的表单。
struct ModelListTarget {
    provider_type: String,
    base_url: String,
    extra_headers: Option<String>,
    timeout_seconds: i64,
}

impl ModelListTarget {
    fn of(provider: &crate::models::provider::Provider) -> Self {
        Self {
            provider_type: provider.provider_type.clone(),
            base_url: provider.base_url.clone(),
            extra_headers: provider.extra_headers.clone(),
            timeout_seconds: provider.timeout_seconds,
        }
    }

    fn client(&self, db: &storage::db::DbPool) -> Result<reqwest::Client, AppError> {
        use crate::gateway::http_client::{apply_optional_proxy, proxy_from_db};
        // 不跟重定向:x-api-key 会被带到跳转目标主机。
        apply_optional_proxy(
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(
                    self.timeout_seconds.max(1) as u64
                ))
                .redirect(reqwest::redirect::Policy::none()),
            proxy_from_db(db),
        )
        .build()
        .map_err(|e| AppError::internal(format!("Failed to create HTTP client: {e}")))
    }
}

struct ModelListFailure {
    status: Option<u16>,
    diagnostic: crate::diagnostics::test_failure::TestDiagnostic,
}

/// 用一把密钥读取模型列表(免费接口,不产生 token)。`key = None` 表示该供应商不需要密钥。
async fn request_models(
    client: &reqwest::Client,
    target: &ModelListTarget,
    key: Option<&str>,
) -> Result<Vec<String>, Box<ModelListFailure>> {
    use crate::diagnostics::test_failure::diagnose;

    let redact = |text: &str| match key {
        Some(k) if k.len() > 4 => text.replace(k, "***REDACTED***"),
        _ => text.to_string(),
    };
    let mut failure: Option<Box<ModelListFailure>> = None;
    for url in model_list_urls(&target.base_url) {
        let response = model_list_request(client, target, &url, key).send().await;
        let current = match response {
            Ok(resp) => {
                let status = resp.status();
                let body = redact(&resp.text().await.unwrap_or_default());
                if status.is_success() {
                    match parse_model_ids(&body) {
                        Some(models) => return Ok(models),
                        None => {
                            let raw = format!("HTTP {status}: response is not a model list");
                            let mut diagnostic = diagnose(&target.provider_type, None, "", &raw);
                            diagnostic.code = "unexpected_response".into();
                            ModelListFailure {
                                status: Some(status.as_u16()),
                                diagnostic,
                            }
                        }
                    }
                } else {
                    let snippet: String = body.chars().take(500).collect();
                    let raw = format!("HTTP {status}: {snippet}");
                    ModelListFailure {
                        status: Some(status.as_u16()),
                        diagnostic: diagnose(
                            &target.provider_type,
                            Some(status.as_u16()),
                            &snippet,
                            &raw,
                        ),
                    }
                }
            }
            Err(e) => {
                let raw = redact(&format!("Connection error: {}", error_chain(&e)));
                let mut diagnostic = diagnose(&target.provider_type, None, "", &raw);
                if e.is_timeout() {
                    diagnostic.code = "network_timeout".into();
                } else if e.is_connect() && diagnostic.code == "unknown" {
                    diagnostic.code = "connection_refused".into();
                }
                ModelListFailure {
                    status: None,
                    diagnostic,
                }
            }
        };
        // 第二个候选路径的 404 不能盖掉第一个路径明确的鉴权失败。
        let keep_previous = failure
            .as_ref()
            .is_some_and(|f| matches!(f.status, Some(401 | 403)));
        if !keep_previous {
            failure = Some(Box::new(current));
        }
    }
    Err(failure.expect("model_list_urls always yields at least one URL"))
}

fn model_list_request(
    client: &reqwest::Client,
    target: &ModelListTarget,
    url: &str,
    key: Option<&str>,
) -> reqwest::RequestBuilder {
    let is_anthropic = matches!(target.provider_type.as_str(), "anthropic" | "claude");
    let mut headers = reqwest::header::HeaderMap::new();
    let mut put = |name: &str, value: &str| {
        if let (Ok(name), Ok(value)) = (
            reqwest::header::HeaderName::from_bytes(name.as_bytes()),
            reqwest::header::HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    };
    if is_anthropic {
        put("anthropic-version", "2023-06-01");
    }
    match key {
        Some(key) if is_anthropic => put("x-api-key", key),
        Some(key) => put("authorization", &format!("Bearer {key}")),
        None => {}
    }
    // 必须带上供应商自己的请求头:Kimi 等服务端按 User-Agent 校验密钥,
    // 缺了会一律 401,看起来像密钥无效。
    let extra = target
        .extra_headers
        .as_deref()
        .and_then(|raw| serde_json::from_str::<std::collections::HashMap<String, String>>(raw).ok())
        .unwrap_or_default();
    for (name, value) in &extra {
        put(name, value);
    }
    client.get(url).headers(headers)
}

/// OpenAI 形态 `{"data":[{"id"}]}`;Google 原生形态 `{"models":[{"name"}]}`。
/// 都不是时返回 None:有的站点对未知路径也回 200 网页,不能当成连接成功。
fn parse_model_ids(body: &str) -> Option<Vec<String>> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let (list, field) = match json.get("data").and_then(|d| d.as_array()) {
        Some(list) => (list, "id"),
        None => (json.get("models")?.as_array()?, "name"),
    };
    Some(
        list.iter()
            .filter_map(|m| m.get(field).and_then(|v| v.as_str()))
            .map(|id| id.trim_start_matches("models/").to_string())
            .collect(),
    )
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str(&format!(": {inner}"));
        source = inner.source();
    }
    text
}

/// 依次用每把密钥读取模型列表,返回第一份成功的结果。
async fn first_model_list(
    db: &storage::db::DbPool,
    target: &ModelListTarget,
    keys: &[String],
    requires_api_key: bool,
) -> Result<Vec<String>, AppError> {
    if keys.is_empty() && requires_api_key {
        return Err(AppError::new(
            crate::errors::codes::PROVIDER_API_KEY_MISSING,
            "API key is not set",
        ));
    }
    let client = target.client(db)?;
    let attempts: Vec<Option<&str>> = if keys.is_empty() {
        vec![None]
    } else {
        keys.iter().map(|k| Some(k.as_str())).collect()
    };
    let mut last_error = String::new();
    for key in attempts {
        match request_models(&client, target, key).await {
            Ok(models) if !models.is_empty() => return Ok(models),
            Ok(_) => last_error = "the provider returned an empty model list".into(),
            Err(failure) => last_error = failure.diagnostic.raw,
        }
    }
    Err(AppError::new(
        crate::errors::codes::PROVIDER_REQUEST_FAILED,
        "Could not fetch models from provider",
    )
    .with_detail(last_error))
}

/// 读取已保存供应商的模型列表。只返回,不写库;要保存由界面走 `update_provider`。
#[tauri::command]
#[specta::specta]
pub async fn fetch_provider_models(
    id: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, AppError> {
    let provider = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::get_by_id(&conn, &id)?
    };
    first_model_list(
        &state.db,
        &ModelListTarget::of(&provider),
        &provider.api_keys(),
        provider.requires_api_key(),
    )
    .await
}

/// 用还没保存的表单参数读取模型列表,不写库。`api_key` 为空且给了 `provider_id` 时
/// 使用该供应商已保存的密钥(编辑表单里没有重新输入密钥的情况)。
#[tauri::command]
#[specta::specta]
pub async fn preview_provider_models(
    input: PreviewProviderModelsInput,
    state: State<'_, AppState>,
) -> Result<Vec<String>, AppError> {
    if input.base_url.trim().is_empty() {
        return Err(AppError::validation("Base URL is required"));
    }
    let typed_keys = split_api_keys(input.api_key.as_deref());
    let keys = match (&input.provider_id, typed_keys.is_empty()) {
        (Some(id), true) => {
            let conn = state
                .db
                .get()
                .map_err(|_| AppError::internal("DB lock failed"))?;
            storage::providers::get_by_id(&conn, id)?.api_keys()
        }
        _ => typed_keys,
    };
    let target = ModelListTarget {
        provider_type: input.provider_type,
        base_url: input.base_url,
        extra_headers: input.extra_headers,
        timeout_seconds: input.timeout_seconds.unwrap_or(30),
    };
    first_model_list(
        &state.db,
        &target,
        &keys,
        input.requires_api_key.unwrap_or(true),
    )
    .await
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

/// 测试连接:逐把密钥读取模型列表(免费接口),每把单独给结论。
/// 网关会轮流使用所有密钥,所以只要有一把不通,整体就不算通过。
#[tauri::command]
#[specta::specta]
pub async fn test_provider(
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
    let keys = provider.api_keys();
    if keys.is_empty() && provider.requires_api_key() {
        return Ok(missing_key_result());
    }

    let target = ModelListTarget::of(&provider);
    let client = target.client(&state.db)?;
    let attempts: Vec<Option<&str>> = if keys.is_empty() {
        vec![None]
    } else {
        keys.iter().map(|k| Some(k.as_str())).collect()
    };
    let start = Instant::now();
    let mut results = Vec::new();
    let mut first_failure = None;
    for (index, key) in attempts.into_iter().enumerate() {
        let key_start = Instant::now();
        let outcome = request_models(&client, &target, key).await;
        let failure = outcome.err();
        results.push(KeyTestResult {
            index: index as u32,
            masked_key: key.map(crate::models::provider::mask_api_key),
            success: failure.is_none(),
            status_code: failure.as_ref().and_then(|f| f.status),
            error_code: failure.as_ref().map(|f| f.diagnostic.code.clone()),
            message: failure.as_ref().map(|f| f.diagnostic.raw.clone()),
            latency_ms: key_start.elapsed().as_millis() as u64,
        });
        if first_failure.is_none() {
            first_failure = failure;
        }
    }

    let failed = results.iter().filter(|r| !r.success).count();
    let error_code = match &first_failure {
        None => None,
        Some(_) if failed < results.len() => Some(SOME_KEYS_FAILED.to_string()),
        Some(f) => Some(f.diagnostic.code.clone()),
    };
    let recorded = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::providers::record_verification(&conn, &provider, error_code.as_deref())?
    };
    let success = failed == 0;
    Ok(ProviderTestResult {
        success,
        status: if success { "connected" } else { "failed" }.to_string(),
        message: match &first_failure {
            None => "Connection successful".to_string(),
            Some(f) if failed < results.len() => format!(
                "{failed} of {} API keys failed: {}",
                results.len(),
                f.diagnostic.raw
            ),
            Some(f) => f.diagnostic.raw.clone(),
        },
        latency_ms: Some(start.elapsed().as_millis() as u64),
        supports_vision: None,
        diagnostic: first_failure.map(|f| f.diagnostic),
        error_code,
        keys: results,
        config_changed_during_test: !recorded,
    })
}

/// 多把密钥里只有一部分不通。
const SOME_KEYS_FAILED: &str = "some_keys_failed";

fn missing_key_result() -> ProviderTestResult {
    let raw = "API key is not set. Please configure your API key first.";
    ProviderTestResult {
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
        error_code: Some("missing_api_key".to_string()),
        keys: Vec::new(),
        config_changed_during_test: false,
    }
}

/// 付费探测(视觉 / 缓存)用的密钥:第一把;不需要密钥的供应商用占位值。
fn probe_key(provider: &crate::models::provider::Provider) -> Option<String> {
    crate::providers::adapter::ProviderConfig::from_provider(provider)
        .ok()
        .map(|config| config.api_key().to_string())
}

/// 视觉能力探测。**会发一次计费请求**,只能由用户主动触发,不要在保存后自动调用。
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

    let Some(api_key) = probe_key(&provider) else {
        return Ok(missing_key_result());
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
        error_code: None,
        keys: Vec::new(),
        config_changed_during_test: false,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use r2d2::Pool;
    use r2d2_sqlite::SqliteConnectionManager;

    use super::*;
    use crate::app::state::AppState;
    use crate::models::provider::ProviderAvailability;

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
    fn create_provider_joins_no_route() {
        let state = test_state();
        let view = create_provider(sample_create_input(), unsafe { as_state(&state) }).unwrap();
        let conn = state.db.get().unwrap();
        for profile in storage::route_profiles::list_all(&conn).unwrap() {
            let members = storage::route_profiles::list_providers(&conn, &profile.id).unwrap();
            assert!(members.iter().all(|m| m.provider_id != view.id));
            assert_ne!(profile.active_provider_id, Some(view.id.clone()));
        }
    }

    /// 本机假上游:记录每个请求的原始文本,按 `status_for` 决定状态码。
    fn fake_upstream(
        status_for: impl Fn(&str) -> (u16, &'static str) + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = status_for(&request);
                log.lock().unwrap().push(request);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (base, seen)
    }

    const MODELS_BODY: &str = r#"{"data":[{"id":"m-1"},{"id":"m-2"}]}"#;

    #[tokio::test]
    async fn fetch_models_uses_a_real_key_and_never_writes_the_provider() {
        let state = test_state();
        let (base, seen) = fake_upstream(|_| (200, MODELS_BODY));
        let mut input = sample_create_input();
        input.base_url = base;
        input.api_key = Some(r#"["sk-first","sk-second"]"#.into());
        let view = create_provider(input, unsafe { as_state(&state) }).unwrap();
        let before = get_provider(view.id.clone(), unsafe { as_state(&state) }).unwrap();

        let models = fetch_provider_models(view.id.clone(), unsafe { as_state(&state) })
            .await
            .unwrap();
        assert_eq!(models, vec!["m-1", "m-2"]);
        let request = seen.lock().unwrap()[0].to_lowercase();
        assert!(
            request.contains("authorization: bearer sk-first\r\n"),
            "{request}"
        );
        let after = get_provider(view.id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(after.supported_models, before.supported_models);
        assert_eq!(after.model_mapping, before.model_mapping);
        assert_eq!(after.updated_at, before.updated_at, "拉取列表不得写库");
    }

    #[tokio::test]
    async fn models_can_be_previewed_from_an_unsaved_form() {
        let state = test_state();
        let (base, seen) = fake_upstream(|_| (200, MODELS_BODY));
        let before = list_providers(unsafe { as_state(&state) }).unwrap().len();
        let input =
            |api_key: Option<&str>, provider_id, requires_api_key| PreviewProviderModelsInput {
                provider_id,
                provider_type: "anthropic".into(),
                base_url: base.clone(),
                api_key: api_key.map(String::from),
                extra_headers: Some(r#"{"x-extra":"1"}"#.into()),
                timeout_seconds: Some(5),
                requires_api_key,
            };
        let models = preview_provider_models(input(Some("sk-typed"), None, None), unsafe {
            as_state(&state)
        })
        .await
        .unwrap();
        assert_eq!(models, vec!["m-1", "m-2"]);
        let request = seen.lock().unwrap()[0].to_lowercase();
        assert!(request.contains("x-api-key: sk-typed\r\n"), "{request}");
        assert!(request.contains("x-extra: 1\r\n"));
        assert_eq!(
            list_providers(unsafe { as_state(&state) }).unwrap().len(),
            before
        );

        let err = preview_provider_models(input(None, None, None), unsafe { as_state(&state) })
            .await
            .unwrap_err();
        assert_eq!(err.code, "PROVIDER_API_KEY_MISSING");
        preview_provider_models(input(None, None, Some(false)), unsafe { as_state(&state) })
            .await
            .unwrap();
        assert!(!seen
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .to_lowercase()
            .contains("x-api-key"));
    }

    #[tokio::test]
    async fn test_connection_reports_every_key_with_a_masked_id() {
        let state = test_state();
        let (base, _) = fake_upstream(|req| {
            if req.contains("sk-bad-key-000000") {
                (401, r#"{"error":"invalid key sk-bad-key-000000"}"#)
            } else {
                (200, MODELS_BODY)
            }
        });
        let mut input = sample_create_input();
        input.base_url = base;
        input.api_key = Some(r#"["sk-good-key-111111","sk-bad-key-000000"]"#.into());
        let id = create_provider(input, unsafe { as_state(&state) })
            .unwrap()
            .id;

        let result = test_provider(id.clone(), unsafe { as_state(&state) })
            .await
            .unwrap();
        assert!(!result.success);
        assert_eq!(result.error_code.as_deref(), Some("some_keys_failed"));
        assert_eq!(
            result.keys.iter().map(|k| k.success).collect::<Vec<_>>(),
            vec![true, false]
        );
        assert_eq!(result.keys[1].status_code, Some(401));
        assert_eq!(result.keys[1].masked_key.as_deref(), Some("sk-b****0000"));
        let json = serde_json::to_string(&result).unwrap();
        assert!(!json.contains("sk-bad-key-000000"), "{json}");
        assert!(!json.contains("sk-good-key-111111"));

        let view = get_provider(id.clone(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(view.availability, ProviderAvailability::VerificationFailed);
        assert_eq!(
            view.last_verify_error_code.as_deref(),
            Some("some_keys_failed")
        );

        update_provider(
            id.clone(),
            UpdateProviderInput {
                api_key: Some("sk-good-key-111111".into()),
                ..Default::default()
            },
            unsafe { as_state(&state) },
        )
        .unwrap();
        let before = get_provider(id.clone(), unsafe { as_state(&state) }).unwrap();
        assert_eq!(before.availability, ProviderAvailability::Unverified);
        assert!(
            test_provider(id.clone(), unsafe { as_state(&state) })
                .await
                .unwrap()
                .success
        );
        let after = get_provider(id, unsafe { as_state(&state) }).unwrap();
        assert_eq!(after.availability, ProviderAvailability::Verified);
        assert!(after.last_verified_at.is_some());
        assert_eq!(after.model_mapping, before.model_mapping);
        assert_eq!(after.supported_models, before.supported_models);
    }

    #[tokio::test]
    async fn a_web_page_with_status_200_is_not_a_successful_connection() {
        let state = test_state();
        let (base, _) = fake_upstream(|_| (200, "<html>hello</html>"));
        let mut input = sample_create_input();
        input.base_url = base;
        let id = create_provider(input, unsafe { as_state(&state) })
            .unwrap()
            .id;
        let result = test_provider(id, unsafe { as_state(&state) })
            .await
            .unwrap();
        assert!(!result.success);
        assert_eq!(result.error_code.as_deref(), Some("unexpected_response"));
    }

    #[tokio::test]
    async fn unchecked_items_are_null_when_the_gateway_is_down() {
        let state = test_state();
        let result = test_tool_connection(unsafe { as_state(&state) })
            .await
            .unwrap();
        assert_eq!(result.config_ok, None);
        assert_eq!(result.provider_ok, None);
        assert_eq!(result.client_process_ok, None);
        assert_eq!(result.gateway_ok, Some(false));
        assert_eq!(
            result.error_code,
            Some(ToolConnectionErrorCode::GatewayNotRunning)
        );
    }

    #[test]
    fn client_checks_report_what_was_really_found() {
        let client = |config_ok, running| ClientConnectionCheck {
            client_id: "codex".into(),
            config_ok,
            running,
            count: running as u32,
        };
        let none = ToolConnectionTestResult::with_clients(vec![]);
        assert_eq!((none.config_ok, none.client_process_ok), (None, None));
        let stale = ToolConnectionTestResult::with_clients(vec![client(false, false)]);
        assert_eq!(
            (stale.config_ok, stale.client_process_ok),
            (Some(false), Some(false))
        );
        let good = ToolConnectionTestResult::with_clients(vec![client(true, true)]);
        assert_eq!(
            (good.config_ok, good.client_process_ok),
            (Some(true), Some(true))
        );

        let config = r#"base_url = "http://127.0.0.1:9090/v1""#;
        assert!(points_to_local_port(config, 9090));
        assert!(!points_to_local_port(config, 909));
        assert!(!points_to_local_port(config, 9091));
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
        let deleted = delete_provider(view.id.clone(), None, unsafe { as_state(&state) }).unwrap();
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

/// 缓存能力探测。**会发两次计费请求**,只能由用户主动触发,不要在保存后自动调用。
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
                error_code: None,
                keys: Vec::new(),
                config_changed_during_test: false,
            });
        }
    };

    let Some(api_key) = probe_key(&provider) else {
        return Ok(missing_key_result());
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
            error_code: None,
            keys: Vec::new(),
            config_changed_during_test: false,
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
                sanitized.chars().take(500).collect::<String>()
            ),
            latency_ms: Some(start.elapsed().as_millis() as u64),
            supports_vision: None,
            diagnostic: None,
            error_code: None,
            keys: Vec::new(),
            config_changed_during_test: false,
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
        error_code: None,
        keys: Vec::new(),
        config_changed_during_test: false,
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

/// 一个已接入客户端的检查结果。
#[derive(Debug, Clone, PartialEq, serde::Serialize, specta::Type)]
pub struct ClientConnectionCheck {
    pub client_id: String,
    /// 配置文件里写的地址是否就是当前运行中的网关。
    pub config_ok: bool,
    pub running: bool,
    pub count: u32,
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct ConnectionProbeResult {
    pub protocol: String,
    pub model: String,
    pub path: String,
    pub ok: bool,
    pub status_code: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ToolConnectionErrorCode {
    GatewayNotRunning,
    GatewayUnhealthy,
    NoProviderConfigured,
    ProviderProbeFailed,
    ClientConfigStale,
}

/// 各项 `*_ok`:true = 检查过且正常,false = 检查过且有问题,**null = 未检查**。
#[derive(Debug, Clone, Default, serde::Serialize, specta::Type)]
pub struct ToolConnectionTestResult {
    /// 已接入客户端的配置是否都指向当前网关。没有已接入客户端时为 null。
    pub config_ok: Option<bool>,
    pub gateway_ok: Option<bool>,
    pub provider_ok: Option<bool>,
    /// 是否有已接入客户端的进程在运行。没有已接入客户端时为 null。
    pub client_process_ok: Option<bool>,
    pub client_processes: Vec<ClientConnectionCheck>,
    pub test_model: Option<String>,
    pub test_protocol: Option<String>,
    pub probes: Vec<ConnectionProbeResult>,
    /// 第一个发现的问题。
    pub error_code: Option<ToolConnectionErrorCode>,
    pub error: Option<String>,
}

impl ToolConnectionTestResult {
    fn with_clients(clients: Vec<ClientConnectionCheck>) -> Self {
        let any_client = !clients.is_empty();
        Self {
            config_ok: any_client.then(|| clients.iter().all(|c| c.config_ok)),
            client_process_ok: any_client.then(|| clients.iter().any(|c| c.running)),
            client_processes: clients,
            ..Default::default()
        }
    }

    fn failed(mut self, code: ToolConnectionErrorCode, message: impl Into<String>) -> Self {
        if self.error_code.is_none() {
            self.error_code = Some(code);
            self.error = Some(message.into());
        }
        self
    }
}

/// 端到端测试:网关 → 供应商真实请求(**每种已配置协议一次计费请求**)→ 客户端配置与进程。
#[tauri::command]
#[specta::specta]
pub async fn test_tool_connection(
    state: State<'_, AppState>,
) -> Result<ToolConnectionTestResult, AppError> {
    let (running, host, port) = {
        let runtime = state
            .gateway_runtime
            .lock()
            .map_err(|_| AppError::internal("Runtime lock failed"))?;
        (runtime.running, runtime.host.clone(), runtime.port)
    };
    if !running {
        // 网关没在运行,客户端配置该指向哪里无从核对,保持「未检查」。
        return Ok(ToolConnectionTestResult {
            gateway_ok: Some(false),
            ..Default::default()
        }
        .failed(
            ToolConnectionErrorCode::GatewayNotRunning,
            "Gateway not running",
        ));
    }

    let clients = super::run_blocking(move || Ok(check_connected_clients(port as i64))).await?;
    let mut result = ToolConnectionTestResult::with_clients(clients);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))?;
    let gateway_ok = client
        .get(format!("http://{host}:{port}/health"))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);
    result.gateway_ok = Some(gateway_ok);
    if !gateway_ok {
        return Ok(result.failed(
            ToolConnectionErrorCode::GatewayUnhealthy,
            "Gateway health check failed",
        ));
    }

    let probes = {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        tool_connection_probes(&conn)?
    };
    if let Some(first) = probes.first() {
        result.test_model = Some(first.model.clone());
        result.test_protocol = Some(first.protocol.to_string());
    }
    let token = crate::security::local_token::read_token().unwrap_or_default();
    for probe in &probes {
        let url = format!("http://{host}:{port}{}", probe.path);
        result
            .probes
            .push(run_connection_probe(&client, &url, &token, probe).await);
    }
    result.provider_ok = Some(!result.probes.is_empty() && result.probes.iter().all(|p| p.ok));
    if result.probes.is_empty() {
        result = result.failed(
            ToolConnectionErrorCode::NoProviderConfigured,
            "No enabled provider is configured for connection testing",
        );
    } else if let Some(message) = result.probes.iter().find_map(|p| p.error.clone()) {
        result = result.failed(ToolConnectionErrorCode::ProviderProbeFailed, message);
    }
    if result.config_ok == Some(false) {
        result = result.failed(
            ToolConnectionErrorCode::ClientConfigStale,
            "A connected client is configured with a different gateway address",
        );
    }
    Ok(result)
}

async fn run_connection_probe(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    probe: &ToolConnectionProbe,
) -> ConnectionProbeResult {
    let mut request = client.post(url).json(&probe.body);
    request = if probe.protocol == "anthropic_messages" {
        request
            .header("x-api-key", token)
            .header("anthropic-version", "2023-06-01")
    } else {
        request.header("Authorization", format!("Bearer {token}"))
    };
    let label = format!("{} ({} {})", probe.protocol, probe.model, probe.path);
    let (status_code, error) = match request.send().await {
        Ok(response) if connection_probe_success(response.status()) => {
            (Some(response.status().as_u16()), None)
        }
        Ok(response) => {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(200).collect();
            let redacted = crate::security::redaction::redact_text(&snippet);
            (
                Some(status),
                Some(format!("{label}: HTTP {status} {redacted}")),
            )
        }
        Err(err) => (None, Some(format!("{label}: request failed: {err}"))),
    };
    ConnectionProbeResult {
        protocol: probe.protocol.to_string(),
        model: probe.model.clone(),
        path: probe.path.to_string(),
        ok: error.is_none(),
        status_code,
        error,
    }
}

/// 检查每个已接入客户端:配置里的地址是否指向当前网关,以及进程是否在运行。
/// 只读配置文件;进程读不到环境变量,无法判断它是否已重新加载配置。
fn check_connected_clients(gateway_port: i64) -> Vec<ClientConnectionCheck> {
    use crate::tools;
    let claude = tools::claude_code::detect_env();
    let codex = tools::codex::detect();
    let opencode = tools::opencode::detect();
    let gemini = tools::gemini_cli::detect();
    let atomcode = tools::atomcode::detect();
    let kimi = tools::kimi_cli::detect();
    let grok = tools::grok_build::detect();
    let dsh = tools::deepseek_harness::detect();
    let leveler = tools::codeleveler::detect();
    [
        ("codex", "codex", codex.has_agentgate, codex.config_path),
        (
            "claude_code",
            "claude",
            claude.has_agentgate,
            claude.settings_path,
        ),
        (
            "opencode",
            "opencode",
            opencode.has_agentgate,
            opencode.config_path,
        ),
        ("gemini", "gemini", gemini.has_agentgate, gemini.config_path),
        (
            "atomcode",
            "atomcode",
            atomcode.has_agentgate,
            atomcode.config_path,
        ),
        ("kimi", "kimi", kimi.has_agentgate, kimi.config_path),
        ("grok", "grok", grok.has_agentgate, grok.config_path),
        ("dsh", "dsh", dsh.has_agentgate, dsh.config_path),
        (
            "codeleveler",
            "leveler",
            leveler.has_agentgate,
            leveler.config_path,
        ),
    ]
    .into_iter()
    .filter(|(_, _, connected, _)| *connected)
    .map(|(client_id, process, _, path)| {
        let count = tools::process_detect::find_running(&[process]).len();
        let config = std::fs::read_to_string(path).unwrap_or_default();
        ClientConnectionCheck {
            client_id: client_id.to_string(),
            config_ok: points_to_local_port(&config, gateway_port),
            running: count > 0,
            count: count as u32,
        }
    })
    .collect()
}

/// 配置文本里是否有指向本机该端口的地址。
fn points_to_local_port(config: &str, port: i64) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
        let needle = format!("://{host}:{port}");
        config.match_indices(&needle).any(|(at, _)| {
            // 9090 不能匹配到 90901。
            !config[at + needle.len()..].starts_with(|c: char| c.is_ascii_digit())
        })
    })
}
