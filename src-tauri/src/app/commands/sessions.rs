use tauri::{Manager, State};

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::session_host::{
    list_page, projects, read_page, scan, scan_status, ScanReport, SessionListPage,
    SessionListQuery, SessionReadPage, SessionReadQuery,
};

fn data_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, AppError> {
    app.path()
        .app_data_dir()
        .map_err(|err| AppError::internal(err.to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn session_list(
    query: SessionListQuery,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<SessionListPage, AppError> {
    let data_dir = data_dir(&app)?;
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        list_page(&conn, &data_dir, query)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_read(
    query: SessionReadQuery,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<SessionReadPage, AppError> {
    let data_dir = data_dir(&app)?;
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        read_page(&conn, &data_dir, query)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_refresh(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<ScanReport, AppError> {
    let data_dir = data_dir(&app)?;
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        scan(&conn, &data_dir)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_scan_status(state: State<'_, AppState>) -> Result<ScanReport, AppError> {
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        scan_status(&conn)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_projects(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<String>, AppError> {
    let data_dir = data_dir(&app)?;
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        projects(&conn, &data_dir)
    })
    .await
}
