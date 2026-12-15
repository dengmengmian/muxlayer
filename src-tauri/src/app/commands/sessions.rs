use tauri::{Manager, State};

use crate::app::state::AppState;
use crate::errors::AppError;
use crate::session_host::leveler_discover::{self, RuntimeProbe};
use crate::session_host::{
    find_item, leveler_shared, list_page, projects, read_page, resume_command, scan, scan_status,
    ApprovalDecision, ControlError, ControlOutcome, LiveSessionView, ScanReport, SessionListItem,
    SessionListPage, SessionListQuery, SessionOperation, SessionReadPage, SessionReadQuery,
    SessionRef,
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

/// 按身份取一条会话，深链和待处理提醒用。还没进索引时返回空。
#[tauri::command]
#[specta::specta]
pub async fn session_find(
    agent: String,
    native_session_id: String,
    namespace: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<SessionListItem>, AppError> {
    let data_dir = data_dir(&app)?;
    let db = state.db.clone();
    super::run_blocking(move || {
        let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
        find_item(&conn, &data_dir, &agent, &native_session_id, &namespace)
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
    let error = AppError::new(err.code(), err.to_string());
    match err {
        // 让界面知道是哪几题没答，不用解析文字。
        ControlError::AnswerMissing { questions } => {
            error.with_detail(serde_json::json!({ "questions": questions }).to_string())
        }
        _ => error,
    }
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

/// 手动重连：只恢复订阅，不启动 Runtime，不执行任务。
#[tauri::command]
#[specta::specta]
pub async fn session_leveler_reconnect(session: SessionRef) -> Result<LiveSessionView, AppError> {
    super::run_blocking(move || leveler_shared().reconnect(&session).map_err(map_control)).await
}

/// 停止自动重连，停在离线状态。
#[tauri::command]
#[specta::specta]
pub async fn session_leveler_cancel_reconnect(
    session: SessionRef,
) -> Result<LiveSessionView, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .cancel_reconnect(&session)
            .map_err(map_control)
    })
    .await
}

/// 这个会话最近的操作记录，新的在前。
#[tauri::command]
#[specta::specta]
pub async fn session_leveler_operations(
    session: SessionRef,
    limit: Option<u32>,
) -> Result<Vec<SessionOperation>, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .operations(&session, limit.unwrap_or(50))
            .map_err(map_control)
    })
    .await
}

/// 用户确认知道某条命令结果未知。不重发，也不改变结果。
#[tauri::command]
#[specta::specta]
pub async fn session_leveler_acknowledge_operation(
    session: SessionRef,
    operation_id: String,
) -> Result<SessionOperation, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .acknowledge_operation(&session, &operation_id)
            .map_err(map_control)
    })
    .await
}

/// 按日志里的会话来源给出终端恢复命令。没有可靠恢复方式时返回空。
#[tauri::command]
#[specta::specta]
pub async fn session_resume_command(
    session_id: String,
    source: String,
) -> Result<Option<String>, AppError> {
    super::run_blocking(move || Ok(resume_command_for_log(&session_id, &source))).await
}

/// 「mixed」和「gateway」的会话走过网关，但没说是哪个客户端，看本地日志在谁那里。
fn resume_command_for_log(session_id: &str, source: &str) -> Option<String> {
    let has_messages = |read: Result<Vec<_>, AppError>| read.is_ok_and(|items| !items.is_empty());
    let client = match source {
        "mixed" | "gateway"
            if has_messages(crate::session_sync::claude::read_conversation(session_id)) =>
        {
            "claude_session"
        }
        "mixed" | "gateway"
            if has_messages(crate::session_sync::codex::read_conversation(session_id)) =>
        {
            "codex_session"
        }
        other => other,
    };
    resume_command(client, session_id)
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
    operation_id: Option<String>,
) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .resume_task(&session, &content, operation_id.as_deref().unwrap_or(""))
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
    decision: ApprovalDecision,
    confirm_persistent: Option<bool>,
) -> Result<ControlOutcome, AppError> {
    super::run_blocking(move || {
        leveler_shared()
            .approval(
                &session,
                &request_id,
                decision,
                confirm_persistent.unwrap_or(false),
            )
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
