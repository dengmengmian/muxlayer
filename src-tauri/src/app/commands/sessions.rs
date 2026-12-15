use tauri::{Manager, State};

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::session_host::leveler_discover::{self, RuntimeProbe};
use crate::session_host::{
    leveler_shared, list_page, projects, read_page, scan, scan_status, ControlError,
    ControlOutcome, LiveSessionView, ScanReport, SessionListPage, SessionListQuery,
    SessionReadPage, SessionReadQuery, SessionRef,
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

fn sockets_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("session-host-leveler-sockets.json")
}

fn map_control(err: ControlError) -> AppError {
    let code = match err {
        ControlError::NotCodeleveler | ControlError::Unsupported { .. } => "LEVELER_UNSUPPORTED",
        ControlError::RuntimeOffline { .. } => "LEVELER_RUNTIME_OFFLINE",
        ControlError::SessionMissing { .. } => "LEVELER_SESSION_MISSING",
        ControlError::OutcomeUnknown { .. } => "LEVELER_OUTCOME_UNKNOWN",
        ControlError::Conflict { .. } => "LEVELER_CONFLICT",
        ControlError::Rejected { .. } => "LEVELER_REJECTED",
        ControlError::Launch { .. } => "LEVELER_LAUNCH",
        ControlError::Protocol { .. } => "LEVELER_PROTOCOL",
    };
    AppError::new(code, err.to_string())
}

fn load_sockets(
    data_dir: &std::path::Path,
) -> Result<Vec<leveler_discover::CustomSocket>, AppError> {
    leveler_discover::load_custom(&sockets_path(data_dir))
        .map_err(|message| AppError::new("LEVELER_PROTOCOL", message))
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_probe(app: tauri::AppHandle) -> Result<Vec<RuntimeProbe>, AppError> {
    let data_dir = data_dir(&app)?;
    super::run_blocking(move || {
        let custom = load_sockets(&data_dir)?;
        Ok(leveler_shared().probe(&custom))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_view(
    session: SessionRef,
) -> Result<Option<LiveSessionView>, AppError> {
    super::run_blocking(move || Ok(leveler_shared().reconcile_view(&session))).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_attach(session: SessionRef) -> Result<LiveSessionView, AppError> {
    super::run_blocking(move || leveler_shared().attach(&session).map_err(map_control)).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_create(
    workspace: String,
    instruction: String,
    collaboration: String,
    request_id: String,
) -> Result<LiveSessionView, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .create(
                std::path::Path::new(&workspace),
                &instruction,
                &collaboration,
                &request_id,
            )
            .map_err(map_control)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_open(session: SessionRef) -> Result<LiveSessionView, AppError> {
    super::run_blocking(move || leveler_shared().open_session(&session).map_err(map_control)).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_resume(
    session: SessionRef,
    content: String,
) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .resume_task(&session, &content)
            .map_err(map_control)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_send(
    session: SessionRef,
    content: String,
    message_id: String,
) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .send(&session, &content, &message_id)
            .map_err(map_control)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_interrupt(session: SessionRef) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || leveler_shared().interrupt(&session).map_err(map_control)).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_approval(
    session: SessionRef,
    request_id: String,
    decision: String,
) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .approval(&session, &request_id, &decision)
            .map_err(map_control)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_clarification(
    session: SessionRef,
    request_id: String,
    answers: Vec<String>,
) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .clarify(&session, &request_id, &answers)
            .map_err(map_control)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_leveler_add_socket(
    socket: String,
    workspace: String,
    app: tauri::AppHandle,
) -> Result<RuntimeProbe, AppError> {
    let data_dir = data_dir(&app)?;
    super::run_blocking(move || {
        if socket.trim().is_empty() {
            return Err(AppError::new("LEVELER_REJECTED", "socket path is empty"));
        }
        let mut custom = load_sockets(&data_dir)?;
        if !custom.iter().any(|item| item.socket == socket) {
            custom.push(leveler_discover::CustomSocket {
                socket: socket.clone(),
                workspace: workspace.clone(),
            });
        }
        leveler_discover::store_custom(&sockets_path(&data_dir), &custom)
            .map_err(|message| AppError::new("LEVELER_PROTOCOL", message))?;
        let probe = leveler_discover::probe_one(
            std::path::Path::new(&socket),
            &workspace,
            std::time::Duration::from_secs(2),
        );
        leveler_shared().note_probe(probe.clone());
        Ok(probe)
    })
    .await
}
