//! Tauri commands for the Agent Gateway Desktop pages.

use tauri::State;

use crate::agent_gateway::TaskQuery;
use crate::app::agent_gateway as management;
use crate::app::state::AppState;
use crate::errors::{codes, AppError};

fn data_dir() -> Result<std::path::PathBuf, AppError> {
    management::data_dir()
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_overview(
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayOverview, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    management::overview(&dir, serve.as_deref()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_agent_gateway_agent_path(
    agent_id: String,
    path: Option<String>,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayPathResult, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let path = path
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from);
    management::save_agent_path(&dir, &agent_id, path, serve.as_deref()).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_agent_gateway_serve_path(
    path: Option<String>,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayCliStatus, AppError> {
    let path = path
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from);
    management::save_serve_setting(&state.db, path).await
}

#[tauri::command]
#[specta::specta]
pub async fn test_agent_gateway_agent(
    agent_id: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayTestResult, AppError> {
    if !confirmed {
        return Err(AppError::validation(
            "Confirm that the connection test may consume model usage",
        ));
    }
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::test_agent(&agent_id, &dir, &cli, true).await
}

#[tauri::command]
#[specta::specta]
pub async fn start_agent_gateway_service(
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayServiceStatus, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::start_service(&dir, &cli).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_service_status(
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayServiceStatus, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    Ok(management::service_status(&dir, &cli).await)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_agent_gateway_service(
    force: bool,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayStopOutcome, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::stop_service(&dir, &cli, force).await
}

#[tauri::command]
#[specta::specta]
pub async fn restart_agent_gateway_service(
    force: bool,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayStopOutcome, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::restart_service(&dir, &cli, force).await
}

/// Agent 任务列表。服务没在跑也能看历史。
#[tauri::command]
#[specta::specta]
pub async fn list_agent_gateway_tasks(
    query: TaskQuery,
) -> Result<management::AgentGatewayTaskList, AppError> {
    management::list_tasks(&data_dir()?, query).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_task(
    task_id: String,
) -> Result<management::AgentGatewayTaskDetail, AppError> {
    management::task_detail(&data_dir()?, task_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_agent_gateway_task(
    task_id: String,
) -> Result<management::AgentGatewayTaskDetail, AppError> {
    management::cancel_task(&data_dir()?, &task_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn run_agent_gateway_task(
    request: management::AgentGatewayRunRequest,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayTaskDetail, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::run_task(&dir, &cli, request).await
}

#[tauri::command]
#[specta::specta]
pub async fn continue_agent_gateway_task(
    session_id: String,
    prompt: String,
    permission: Option<String>,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayTaskDetail, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::continue_task(&dir, &cli, session_id, prompt, permission).await
}

#[tauri::command]
#[specta::specta]
pub async fn steer_agent_gateway_task(
    task_id: String,
    prompt: String,
    mode: String,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewaySteerResult, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::steer_task(&dir, &cli, task_id, prompt, mode).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_agent_gateway_approvals(
    task_id: Option<String>,
    status: Option<String>,
) -> Result<Vec<crate::agent_gateway::ApprovalRequestRecord>, AppError> {
    management::list_approvals(&data_dir()?, task_id, status).await
}

#[tauri::command]
#[specta::specta]
pub async fn respond_agent_gateway_approval(
    approval_id: String,
    decision: String,
    state: State<'_, AppState>,
) -> Result<crate::agent_gateway::ApprovalRequestRecord, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::respond_approval(&dir, &cli, approval_id, decision).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_task_tree(
    root_task_id: String,
    state: State<'_, AppState>,
) -> Result<crate::agent_gateway::TaskTreeResponse, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::task_tree(&dir, &cli, root_task_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_task_events(
    task_id: String,
    after_seq: u64,
    limit: u32,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayEvents, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(serve.as_deref()).await;
    management::task_events(&dir, &cli, task_id, after_seq, limit).await
}

#[tauri::command]
#[specta::specta]
pub async fn configure_agent_gateway_mcp(
    client: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayMcpResult, AppError> {
    let serve = management::load_serve_setting(&state.db)?;
    management::configure_client(&client, serve.as_deref(), confirmed).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_agent_gateway_mcp(
    client: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayMcpResult, AppError> {
    let serve = management::load_serve_setting(&state.db)?;
    management::remove_client(&client, serve.as_deref(), confirmed).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_mcp_copy(
    client: String,
    state: State<'_, AppState>,
) -> Result<management::AgentGatewayMcpCopy, AppError> {
    let setting = management::load_serve_setting(&state.db)?;
    let cli = management::probe_serve(setting.as_deref()).await;
    management::mcp_copy(&client, cli.path.as_deref())
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_gateway_diagnostics(state: State<'_, AppState>) -> Result<String, AppError> {
    let dir = data_dir()?;
    let serve = management::load_serve_setting(&state.db)?;
    management::diagnostics(&dir, serve.as_deref()).await
}

#[tauri::command]
#[specta::specta]
pub fn open_agent_gateway_data_dir() -> Result<bool, AppError> {
    let dir = data_dir()?;
    std::fs::create_dir_all(&dir).map_err(|error| {
        AppError::new(
            codes::AGENT_GATEWAY_PATH_INVALID,
            format!("Cannot create Agent Gateway data directory: {error}"),
        )
    })?;
    open::that(&dir).map_err(|error| AppError::internal(format!("Cannot open folder: {error}")))?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub async fn refresh_agent_gateway_registry() -> Result<management::RegistryRefreshReport, AppError>
{
    management::registry_refresh(&data_dir()?).await
}

#[tauri::command]
#[specta::specta]
pub async fn validate_agent_gateway_manifest(
    raw: String,
) -> Result<management::ManifestValidation, AppError> {
    management::validate_manifest(&data_dir()?, &raw)
}

#[tauri::command]
#[specta::specta]
pub async fn import_agent_gateway_manifest(
    raw: String,
) -> Result<management::ManifestImportResult, AppError> {
    management::import_manifest(&data_dir()?, &raw).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_agent_gateway_manifest(agent_id: String) -> Result<bool, AppError> {
    management::remove_manifest(&data_dir()?, &agent_id).await?;
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub async fn set_agent_gateway_agent_enabled(
    agent_id: String,
    enabled: bool,
) -> Result<management::AgentDescriptor, AppError> {
    management::set_agent_enabled(&data_dir()?, &agent_id, enabled).await
}

#[tauri::command]
#[specta::specta]
pub async fn setup_agent_gateway_host(
    host_id: String,
    repair: bool,
    state: State<'_, AppState>,
) -> Result<management::HostSetupOutcome, AppError> {
    let serve = management::load_serve_setting(&state.db)?;
    management::setup_host_integration(&data_dir()?, serve.as_deref(), &host_id, repair).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_agent_gateway_host(
    host_id: String,
    force: bool,
    state: State<'_, AppState>,
) -> Result<management::HostSetupOutcome, AppError> {
    let serve = management::load_serve_setting(&state.db)?;
    management::remove_host_integration(&data_dir()?, serve.as_deref(), &host_id, force).await
}

#[tauri::command]
#[specta::specta]
pub async fn verify_agent_gateway_host(
    host_id: String,
    state: State<'_, AppState>,
) -> Result<management::HostVerification, AppError> {
    let serve = management::load_serve_setting(&state.db)?;
    management::verify_host_integration(&data_dir()?, serve.as_deref(), &host_id).await
}
