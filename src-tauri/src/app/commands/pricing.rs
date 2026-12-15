use tauri::State;

use crate::app::state::AppState;
use crate::errors::AppError;

// ── Pricing Commands ──────────────────────────────────────────

#[tauri::command]
#[specta::specta]
pub fn list_model_pricing(
    state: State<'_, AppState>,
) -> Result<Vec<crate::storage::pricing::ModelPricing>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::pricing::list_all(&conn)
}

/// 为一个供应商的一个模型设价:新增一条生效记录,保留历史,不改已记录的请求成本。
/// 之前因为没有价格而算不出花费的请求马上补算,不等下次启动才突然变。
#[tauri::command]
#[specta::specta]
pub async fn set_model_price(
    state: State<'_, AppState>,
    input: crate::storage::pricing::SetModelPriceInput,
) -> Result<crate::storage::pricing::PriceRecord, AppError> {
    super::logs::run_blocking_db(&state, move |conn| {
        crate::storage::pricing::save_price(conn, input)
    })
    .await
}

/// 自定义价格的全部记录(含历史),新的在前。参数缺省表示不筛选。
#[tauri::command]
#[specta::specta]
pub fn list_price_history(
    state: State<'_, AppState>,
    provider_id: Option<String>,
    model_pattern: Option<String>,
) -> Result<Vec<crate::storage::pricing::PriceRecord>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::pricing::list_records(&conn, provider_id.as_deref(), model_pattern.as_deref())
}

/// 某个供应商的这些模型现在按什么价计费。
#[tauri::command]
#[specta::specta]
pub fn get_effective_prices(
    state: State<'_, AppState>,
    provider_id: String,
    models: Vec<String>,
) -> Result<Vec<crate::storage::pricing::EffectivePrice>, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::pricing::effective_prices(&conn, &provider_id, &models)
}

/// 旧界面用:按供应商名字或类型改价。新界面用 `set_model_price`。
#[tauri::command]
#[specta::specta]
pub fn upsert_model_pricing(
    state: State<'_, AppState>,
    provider: String,
    model_pattern: String,
    input_price: f64,
    output_price: f64,
) -> Result<crate::storage::pricing::ModelPricing, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::pricing::upsert_custom(
        &conn,
        &provider,
        &model_pattern,
        input_price,
        output_price,
    )
}

/// 停用一条自定义价,之后恢复使用内置默认价。历史保留。
#[tauri::command]
#[specta::specta]
pub fn delete_model_pricing(state: State<'_, AppState>, id: String) -> Result<bool, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    crate::storage::pricing::delete_custom(&conn, &id)
}
