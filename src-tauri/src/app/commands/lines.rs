//! 线路运行状态与逻辑请求查询。

use tauri::State;

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::gateway::line_status::LineOverview;
use crate::models::request_log::{RequestPage, RequestQuery, RequestTrace};
use crate::storage::request_logs;

async fn read<T, F>(state: &State<'_, AppState>, f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce(&rusqlite::Connection) -> Result<T, AppError> + Send + 'static,
{
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db
            .get()
            .map_err(|e| AppError::internal(format!("DB pool unavailable: {e}")))?;
        f(&conn)
    })
    .await
}

/// 全部线路的真实状态:配置首选、预计使用、正在应答、最近应答、最近切换。
#[tauri::command]
#[specta::specta]
pub async fn get_line_overview(state: State<'_, AppState>) -> Result<LineOverview, AppError> {
    read(&state, crate::gateway::line_status::overview).await
}

/// 按逻辑请求列出(一次请求的多次上游尝试只算一条)。
#[tauri::command]
#[specta::specta]
pub async fn list_requests(
    query: RequestQuery,
    state: State<'_, AppState>,
) -> Result<RequestPage, AppError> {
    read(&state, move |conn| {
        request_logs::list_requests(conn, &query)
    })
    .await
}

/// 一条请求的完整尝试链。
#[tauri::command]
#[specta::specta]
pub async fn get_request_trace(
    request_id: String,
    state: State<'_, AppState>,
) -> Result<RequestTrace, AppError> {
    read(&state, move |conn| {
        request_logs::get_request_trace(conn, &request_id)
    })
    .await
}
