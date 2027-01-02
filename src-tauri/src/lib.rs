// 以下为设计性/纯样式 clippy lint,与逻辑无关,crate 级放行:
// - too_many_arguments / type_complexity:协议转换函数参数天然多,硬拆成参数结构体属于提前抽象;
// - doc_lazy_continuation / doc_overindented_list_items:仅注释续行排版,强改会破坏既有中文对齐。
#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]
#![allow(clippy::doc_lazy_continuation)]
#![allow(clippy::doc_overindented_list_items)]

pub mod agent_gateway;
#[cfg(feature = "desktop")]
mod app;
#[cfg(feature = "desktop")]
pub mod cleanup;
#[cfg(feature = "desktop")]
pub mod clipboard;
pub mod compat;
#[cfg(feature = "desktop")]
pub mod host_integration;
#[cfg(feature = "desktop")]
mod screenshot;
#[cfg(feature = "desktop")]
mod shortcuts;
// diagnostics 里 speedtest / test_failure 被网关和模型层使用(cli 也需要);
// 自检 / 诊断包 / 后台探测只服务桌面命令,在 diagnostics/mod.rs 内按 desktop 门控。
mod diagnostics;
pub mod errors;
pub(crate) mod fsutil;
pub mod gateway;
pub mod models;
pub mod protocol;
pub mod providers;
pub mod runtime;
pub mod security;
pub mod session_host;
pub mod session_sync;
pub mod storage;
// 客户端接入(写 ~/.codex 等配置)只由桌面命令调用,headless cli 不编译。
#[cfg(feature = "desktop")]
mod tools;
/// 接入客户端的对外入口,供真实客户端验收(tests/real_clients.rs)使用。
#[cfg(feature = "desktop")]
pub mod client_access {
    pub use crate::tools::{client_change, client_registry, client_status};
}
pub mod transform;
pub mod wake;

#[cfg(feature = "desktop")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "desktop")]
use tauri::menu::{MenuBuilder, MenuItemBuilder};
#[cfg(feature = "desktop")]
use tauri::tray::TrayIconBuilder;
#[cfg(feature = "desktop")]
use tauri::webview::WebviewWindowBuilder;
#[cfg(feature = "desktop")]
use tauri::Manager;
#[cfg(feature = "desktop")]
use tauri_specta::Event;

#[cfg(feature = "desktop")]
use app::commands;
#[cfg(feature = "desktop")]
use app::events::{PetClickThroughChanged, PetMemoryReset, PetOpenGateway, PetOpenLogs};
#[cfg(feature = "desktop")]
use app::state::AppState;
#[cfg(feature = "desktop")]
use cleanup::events::{
    CleanupIndexUpdated, CleanupPlanFinished, CleanupPlanProgress, CleanupScanFinished,
    CleanupScanProgress,
};
#[cfg(feature = "desktop")]
use models::gateway::GatewayRuntimeState;

#[cfg(feature = "desktop")]
const PET_DEFAULT_X: f64 = 100.0;
#[cfg(feature = "desktop")]
const PET_DEFAULT_Y: f64 = 100.0;
#[cfg(feature = "desktop")]
const PET_WIDTH: f64 = 140.0;
#[cfg(feature = "desktop")]
const PET_HEIGHT: f64 = 200.0;

#[cfg(feature = "desktop")]
fn pet_position_on_screen(monitors: &[tauri::Monitor], x: f64, y: f64) -> bool {
    if !x.is_finite() || !y.is_finite() {
        return false;
    }

    monitors.iter().any(|monitor| {
        let pos = monitor.position();
        let size = monitor.size();
        let scale = monitor.scale_factor().max(1.0);
        let left = pos.x as f64 / scale;
        let top = pos.y as f64 / scale;
        let right = left + size.width as f64 / scale;
        let bottom = top + size.height as f64 / scale;

        x + PET_WIDTH > left && x < right && y + PET_HEIGHT > top && y < bottom
    })
}

#[cfg(feature = "desktop")]
fn normalized_pet_position(monitors: &[tauri::Monitor], x: f64, y: f64) -> (f64, f64) {
    if monitors.is_empty() || pet_position_on_screen(monitors, x, y) {
        return (x, y);
    }

    if let Some(monitor) = monitors.first() {
        let pos = monitor.position();
        let scale = monitor.scale_factor().max(1.0);
        (
            pos.x as f64 / scale + PET_DEFAULT_X,
            pos.y as f64 / scale + PET_DEFAULT_Y,
        )
    } else {
        (PET_DEFAULT_X, PET_DEFAULT_Y)
    }
}

#[cfg(feature = "desktop")]
fn move_pet_to_visible_area(app: &tauri::AppHandle, pet_win: &tauri::WebviewWindow) {
    let Ok(position) = pet_win.outer_position() else {
        return;
    };
    let Ok(monitors) = app.available_monitors() else {
        return;
    };
    let (x, y) = normalized_pet_position(&monitors, position.x as f64, position.y as f64);
    if (x - position.x as f64).abs() > f64::EPSILON || (y - position.y as f64).abs() > f64::EPSILON
    {
        let _ = pet_win.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(x, y)));
    }
}

#[cfg(feature = "desktop")]
fn change_pet_visibility(app: &tauri::AppHandle, visible: bool) {
    if let Err(err) = commands::set_pet_visible(visible, app.clone(), app.state()) {
        tracing::warn!("Failed to change pet visibility: {err}");
    }
}

/// 共享的 specta builder:一份 events + commands 清单同时给:
/// 1. dev 时 export TS bindings 到 src/lib/bindings.ts
/// 2. run() 启动时 mount_events,让 Event::emit 时能找到 EventRegistry
/// 3. run() 的 `invoke_handler`(`Builder::invoke_handler()`),命令清单只此一份
///
/// 全部 #[tauri::command] 都已加 #[specta::specta]。
#[cfg(feature = "desktop")]
fn build_specta() -> tauri_specta::Builder<tauri::Wry> {
    use app::events::*;
    use tauri_specta::{collect_commands, collect_events, Builder};

    Builder::<tauri::Wry>::new()
        .typ::<storage::pricing::CostBasis>()
        .commands(collect_commands![
            // Providers
            commands::list_providers,
            commands::get_provider,
            commands::get_provider_keys,
            commands::create_provider,
            commands::update_provider,
            commands::delete_provider,
            commands::set_active_provider,
            commands::fetch_provider_models,
            commands::preview_provider_models,
            commands::test_provider,
            commands::provider_speedtest,
            commands::provider_speedtest_all,
            commands::detect_provider_vision,
            commands::seed_model_capabilities,
            commands::autofill_provider_capabilities,
            // Gateway
            commands::get_gateway_status,
            commands::get_gateway_settings,
            commands::update_gateway_settings,
            commands::get_wake_status,
            commands::start_gateway,
            commands::stop_gateway,
            commands::restart_gateway,
            commands::get_gateway_manager_status,
            commands::set_agent_gateway_auto_start,
            // Logs
            commands::get_line_overview,
            commands::list_requests,
            commands::get_request_trace,
            commands::list_request_logs,
            commands::list_log_models,
            commands::get_session_conversation,
            commands::delete_session,
            commands::count_request_logs,
            commands::get_request_log_detail,
            commands::clear_request_logs,
            commands::aggregate_request_logs_by_session,
            commands::aggregate_cost_by_model,
            commands::aggregate_cost_by_client,
            commands::aggregate_cost_by_provider,
            commands::aggregate_provider_detail_stats,
            commands::aggregate_route_profile_stats,
            commands::sync_claude_sessions,
            commands::sync_codex_sessions,
            commands::sync_gemini_sessions,
            // Tools
            commands::list_tools,
            commands::list_clients,
            commands::get_client_statuses,
            commands::get_client_status,
            commands::preview_client_change,
            commands::execute_client_change,
            commands::plan_client_connection_test,
            commands::run_client_connection_test,
            commands::generate_codex_config,
            // Gateway Auth
            commands::get_gateway_auth_settings,
            commands::regenerate_local_access_token,
            commands::ensure_local_access_token,
            commands::get_local_access_token,
            commands::open_token_folder,
            // Codex Config
            commands::detect_codex_config,
            commands::apply_codex_config,
            commands::disable_codex_agentgate,
            commands::toggle_codex_provider,
            commands::open_codex_config,
            // Claude Code
            commands::detect_claude_desktop,
            commands::preview_claude_desktop_profile,
            commands::apply_claude_desktop_config,
            commands::detect_claude_code_env,
            commands::apply_claude_code_config,
            commands::toggle_claude_code_provider,
            commands::open_claude_code_config,
            commands::generate_claude_code_env,
            // OpenCode
            commands::detect_opencode_config,
            commands::apply_opencode_config,
            commands::generate_opencode_config,
            commands::open_opencode_config,
            // Gemini CLI
            commands::detect_gemini_config,
            commands::apply_gemini_config,
            commands::generate_gemini_config,
            commands::toggle_gemini_provider,
            commands::open_gemini_config,
            commands::detect_provider_cache,
            commands::get_provider_health,
            commands::update_route_provider_conditions,
            // Pricing
            commands::list_model_pricing,
            commands::upsert_model_pricing,
            commands::set_model_price,
            commands::list_price_history,
            commands::get_effective_prices,
            commands::get_budget_status,
            commands::delete_model_pricing,
            // AtomCode
            commands::detect_atomcode_config,
            commands::apply_atomcode_config,
            commands::generate_atomcode_config,
            commands::toggle_atomcode_provider,
            commands::open_atomcode_config,
            // Kimi CLI / Grok Build / DeepSeek Harness
            commands::detect_kimi_config,
            commands::apply_kimi_config,
            commands::generate_kimi_config,
            commands::open_kimi_config,
            commands::detect_grok_config,
            commands::apply_grok_config,
            commands::generate_grok_config,
            commands::open_grok_config,
            commands::detect_dsh_config,
            commands::apply_dsh_config,
            commands::generate_dsh_config,
            commands::open_dsh_config,
            commands::detect_codeleveler_config,
            commands::apply_codeleveler_config,
            commands::generate_codeleveler_config,
            commands::open_codeleveler_config,
            // Post-apply process detection
            commands::detect_client_running,
            commands::kill_client_process,
            commands::restart_codex_desktop,
            commands::codex_desktop_available,
            // Client apply history
            commands::list_client_apply_history,
            commands::clients_with_apply_history,
            commands::list_mcp_servers,
            commands::get_mcp_matrix,
            commands::preview_mcp_change,
            commands::execute_mcp_change,
            commands::upsert_mcp_server,
            commands::rename_mcp_server,
            commands::delete_mcp_server,
            commands::sync_mcp_server,
            commands::export_mcp_servers,
            commands::import_mcp_servers,
            // Agent Gateway Desktop
            commands::get_agent_gateway_overview,
            commands::set_agent_gateway_agent_path,
            commands::set_agent_gateway_serve_path,
            commands::test_agent_gateway_agent,
            commands::get_agent_gateway_service_status,
            commands::start_agent_gateway_service,
            commands::stop_agent_gateway_service,
            commands::restart_agent_gateway_service,
            commands::list_agent_gateway_tasks,
            commands::get_agent_gateway_task,
            commands::cancel_agent_gateway_task,
            commands::run_agent_gateway_task,
            commands::continue_agent_gateway_task,
            commands::steer_agent_gateway_task,
            commands::list_agent_gateway_approvals,
            commands::respond_agent_gateway_approval,
            commands::get_agent_gateway_task_tree,
            commands::get_agent_gateway_task_events,
            commands::configure_agent_gateway_mcp,
            commands::remove_agent_gateway_mcp,
            commands::get_agent_gateway_mcp_copy,
            commands::get_agent_gateway_diagnostics,
            commands::open_agent_gateway_data_dir,
            commands::refresh_agent_gateway_registry,
            commands::validate_agent_gateway_manifest,
            commands::import_agent_gateway_manifest,
            commands::remove_agent_gateway_manifest,
            commands::set_agent_gateway_agent_enabled,
            commands::setup_agent_gateway_host,
            commands::remove_agent_gateway_host,
            commands::verify_agent_gateway_host,
            commands::rollback_client_apply,
            commands::delete_client_apply_history,
            // Route Profiles
            commands::list_route_profiles,
            commands::get_route_profile,
            commands::create_route_profile,
            commands::update_route_profile,
            commands::delete_route_profile,
            commands::set_default_route_profile,
            commands::set_route_profile_mode,
            commands::set_route_active_provider,
            commands::add_provider_to_route,
            commands::remove_provider_from_route,
            commands::reorder_route_providers,
            commands::preview_route_template,
            commands::apply_route_template,
            commands::rollback_route_template,
            commands::has_route_template_rollback,
            commands::get_route_template_rollback,
            commands::preview_route_primary_change,
            commands::apply_route_primary_change,
            commands::preview_provider_delete,
            // Runtime Status
            commands::list_provider_runtime_status,
            commands::reset_provider_runtime_status,
            commands::reset_all_provider_runtime_status,
            // Stats
            commands::get_request_stats,
            commands::get_request_stats_range,
            commands::get_runtime_kpis,
            // Diagnostics
            commands::run_health_check,
            commands::run_database_check,
            commands::run_gateway_auth_check,
            commands::run_provider_check,
            commands::run_codex_config_check,
            commands::run_claude_code_config_check,
            commands::run_route_profile_check,
            commands::run_full_self_test,
            commands::export_diagnostic_bundle,
            commands::open_app_data_dir,
            // Tool Connection Test
            commands::test_tool_connection,
            commands::discover_local_endpoints,
            commands::get_refiner_hint,
            // Pet
            commands::get_pet_settings,
            commands::update_pet_settings,
            commands::set_pet_visible,
            commands::get_pet_gateway_state,
            commands::get_pet_gateway_state_lite,
            commands::get_pet_memory,
            commands::save_pet_memory,
            commands::get_pet_chat_history,
            commands::save_pet_chat_history,
            commands::pet_chat,
            commands::pet_proactive_chat,
            commands::get_pet_proactive_status,
            commands::pet_open_settings,
            commands::get_pet_click_through,
            commands::set_pet_click_through,
            commands::show_pet_context_menu,
            screenshot::screenshot_settings,
            screenshot::screenshot_action,
            screenshot::text::screenshot_recognize,
            screenshot::text::screenshot_translate,
            shortcuts::shortcut_check,
            shortcuts::shortcut_action,
            shortcuts::shortcut_record,
            // Clipboard history
            commands::clipboard_status,
            commands::clipboard_set_enabled,
            commands::clipboard_settings_read,
            commands::clipboard_pick_application,
            commands::clipboard_ignored_app_icons,
            commands::clipboard_source_icons,
            commands::clipboard_settings_apply,
            commands::clipboard_history_page,
            commands::clipboard_perform,
            commands::clipboard_storage_stats,
            commands::clipboard_open_settings,
            commands::clipboard_open_panel,
            commands::clipboard_panel_state,
            commands::clipboard_panel_diagnostics,
            commands::clipboard_hide_panel,
            commands::clipboard_panel_chrome,
            commands::clipboard_sync_panel_geometry,
            commands::clipboard_history_preview,
            commands::clipboard_groups_list,
            commands::clipboard_mutate,
            commands::clipboard_cleanup_preview,
            commands::clipboard_cleanup_confirm,
            commands::clipboard_request_paste_accessibility,
            commands::clipboard_open_accessibility_settings,
            commands::clipboard_reset_history,
            // Config Import / Export
            commands::export_config_json,
            commands::import_config_json,
            // Global instructions (CLAUDE.md / AGENTS.md)
            commands::list_instructions_templates,
            commands::read_global_instructions,
            commands::write_global_instructions,
            commands::apply_instructions_template,
            commands::export_instructions,
            commands::import_instructions,
            // Local skills (~/.claude/skills)
            commands::list_skills,
            commands::get_skills_overview,
            commands::set_skill_enabled,
            commands::delete_skill,
            commands::import_skill_from_zip,
            commands::export_skills,
            commands::import_skills,
            // Window
            commands::set_unsaved_changes,
            commands::confirm_quit,
            commands::cancel_quit,
            commands::save_export_file,
            // Session Host
            commands::session_list,
            commands::session_read,
            commands::session_find,
            commands::session_refresh,
            commands::session_scan_status,
            commands::session_projects,
            commands::session_leveler_probe,
            commands::session_leveler_view,
            commands::session_leveler_attach,
            commands::session_leveler_reconnect,
            commands::session_leveler_cancel_reconnect,
            commands::session_leveler_operations,
            commands::session_leveler_acknowledge_operation,
            commands::session_resume_command,
            commands::session_leveler_create,
            commands::session_leveler_open,
            commands::session_leveler_resume,
            commands::session_leveler_send,
            commands::session_leveler_interrupt,
            commands::session_leveler_approval,
            commands::session_leveler_clarification,
            commands::session_leveler_add_socket,
            // Network Center
            commands::network_overview,
            commands::network_diagnose,
            commands::network_cancel_diagnosis,
            commands::network_proxy_center,
            commands::network_apps_view,
            commands::network_disconnect_connection,
            commands::network_disconnect_app_connections,
            commands::network_connections_view,
            commands::network_processes_view,
            commands::network_observe_now,
            commands::network_system_observation,
            commands::network_startup_warnings,
            commands::network_get_config,
            commands::network_get_active_profile,
            commands::network_save_profile,
            commands::network_upsert_node,
            commands::network_create_profile,
            commands::network_delete_profile,
            commands::network_set_active_profile,
            commands::network_export_config,
            commands::network_import_config,
            commands::network_import_clash_preview,
            commands::network_import_clash_confirm,
            commands::network_resolve_import_input,
            commands::network_take_pending_deeplink,
            commands::network_subscription_preview_new,
            commands::network_outline_preview_new,
            commands::network_subscription_preview_refresh,
            commands::network_subscription_confirm,
            commands::network_delete_subscription,
            commands::network_set_connected,
            commands::network_system_proxy_status,
            commands::network_set_system_proxy,
            commands::network_transparent_status,
            commands::network_set_transparent_enabled,
            commands::network_transparent_uninstall,
            commands::network_tun_status,
            commands::network_tun_coexistence,
            commands::network_set_tun_enabled,
            commands::network_takeover_view,
            commands::network_apply_takeover_mode,
            commands::network_retry_recovery,
            commands::network_install_tun_helper,
            commands::network_open_extension_settings,
            commands::network_probe_node,
            commands::network_probe_all,
            commands::network_terminate_process,
            commands::network_dns_lookup,
            commands::network_dns_state,
            commands::network_clear_dns_cache,
            commands::network_app_launch_env,
            commands::network_restart_app,
            commands::network_reset_policy_quota,
            commands::network_https_debug_view,
            commands::network_https_debug_generate_ca,
            commands::network_https_debug_remove_ca,
            commands::network_https_debug_requests,
            commands::network_https_debug_clear_capture,
            commands::network_module_view,
            commands::network_module_preview,
            commands::network_module_import,
            commands::network_module_set_enabled,
            commands::network_module_remove,
            commands::network_ai_view,
            commands::network_installed_apps,
            commands::network_app_icon,
            // Cleanup Center (R1)
            commands::cleanup_dev_roots_get,
            commands::cleanup_dev_roots_set,
            commands::cleanup_settings_get,
            commands::cleanup_settings_set,
            commands::cleanup_protections_list,
            commands::cleanup_protections_add,
            commands::cleanup_protections_remove,
            commands::cleanup_scan_start,
            commands::cleanup_scan_cancel,
            commands::cleanup_scan_status,
            commands::cleanup_scan_result,
            commands::cleanup_scan_partial,
            commands::cleanup_refresh_project,
            commands::cleanup_refresh_repo,
            commands::cleanup_refresh_root,
            commands::cleanup_refresh_global,
            commands::cleanup_rust_probe,
            commands::cleanup_plan_create,
            commands::cleanup_plan_execute,
            commands::cleanup_plan_cancel,
            commands::cleanup_plan_result,
            commands::cleanup_history_list,
            commands::cleanup_history_get,
            commands::cleanup_pick_folder,
            commands::cleanup_reveal_in_finder,
            commands::cleanup_apps_refresh,
            commands::cleanup_apps_refresh_light,
            commands::cleanup_apps_enrich,
            commands::cleanup_apps_view,
            commands::cleanup_apps_associations,
            commands::cleanup_apps_plan_create,
            commands::cleanup_leftovers_scan,
            commands::cleanup_leftovers_plan_create,
            commands::cleanup_app_icon,
            commands::cleanup_smart_scan_start,
            commands::cleanup_smart_scan_status,
            commands::cleanup_smart_scan_cancel,
            commands::cleanup_smart_view,
            commands::cleanup_smart_plan_create,
            commands::cleanup_smart_trash_info,
            commands::cleanup_trash_purge,
            commands::cleanup_disk_state,
            commands::cleanup_disk_scan_start,
            commands::cleanup_disk_scan_cancel,
            commands::cleanup_disk_node,
            commands::cleanup_disk_refresh,
            commands::cleanup_disk_refresh_cancel,
            commands::cleanup_large_scan_start,
            commands::cleanup_large_status,
            commands::cleanup_large_cancel,
            commands::cleanup_large_view,
            commands::cleanup_large_plan_create,
            commands::cleanup_large_add_exclusion,
            commands::cleanup_dupes_scan_start,
            commands::cleanup_dupes_status,
            commands::cleanup_dupes_cancel,
            commands::cleanup_dupes_view,
            commands::cleanup_dupes_plan_create,
            commands::cleanup_file_plan_execute,
            commands::cleanup_file_plan_cancel,
            commands::cleanup_file_plan_result,
            commands::cleanup_quarantine_list,
            commands::cleanup_quarantine_restore,
            commands::cleanup_quarantine_purge_create,
            commands::cleanup_startup_scan,
            commands::cleanup_startup_last,
            commands::cleanup_startup_open_login_items,
            commands::cleanup_startup_capabilities,
            commands::cleanup_overview,
            commands::cleanup_open_path,
            commands::cleanup_quicklook,
            commands::cleanup_scope_volumes,
            commands::cleanup_scope_get,
            commands::cleanup_scope_set,
            commands::cleanup_scope_resolve,
            commands::cleanup_scope_snapshot_status,
            commands::cleanup_scope_incremental_refresh,
            commands::cleanup_scope_incremental_refresh_cancel,
            commands::cleanup_open_full_disk_access_settings,
            commands::cleanup_unified_scan_start,
            commands::cleanup_unified_scan_status,
            commands::cleanup_unified_scan_cancel,
            commands::cleanup_global_candidates_view,
            commands::cleanup_global_selection_set,
            commands::cleanup_global_plan_create,
            commands::cleanup_index_status,
            commands::cleanup_index_summary,
            commands::cleanup_index_children,
            commands::cleanup_index_files,
            commands::cleanup_index_top,
            commands::cleanup_index_lookup,
            commands::cleanup_index_refresh,
            commands::cleanup_index_reset,
        ])
        // tauri-specta removes the placeholder Channel type when registering events.
        .events(collect_events![
            GatewayActivityChanged,
            PetBubble,
            PetGatewayStateChanged,
            PetSettingsChanged,
            PetClickThroughChanged,
            PetMemoryReset,
            PetChatUpdated,
            PetMemoryChanged,
            PetOpenSettings,
            PetOpenGateway,
            PetOpenLogs,
            app::events::QuitRequested,
            ClipboardHistoryChanged,
            ClipboardStateChanged,
            ClipboardPreferencesChanged,
            CleanupScanProgress,
            CleanupScanFinished,
            CleanupPlanProgress,
            CleanupPlanFinished,
            CleanupIndexUpdated,
        ])
}

/// debug 模式启动时把 TS bindings 写到 src/lib/bindings.ts。
/// 生成文件含 tauri-specta boilerplate(unused imports 等)——加 @ts-nocheck
/// 让 tsc 不去 lint generated artifact。前端 import 这个文件仍能拿类型。
/// BigInt: i64/u64 字段映射成 `number`(JS 没有原生 i64,前端用 number 处理,
/// 超过 2^53 的极端情况靠 backend 保证不出现——AgentGate 的 latency/token
/// count/timestamp 都远小于 2^53)。
#[cfg(debug_assertions)]
#[cfg(feature = "desktop")]
fn bindings_path() -> std::path::PathBuf {
    // Resolve relative to this crate so tests work from any workspace cwd.
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/bindings.ts")
}

#[cfg(debug_assertions)]
#[cfg(feature = "desktop")]
fn export_ts_bindings(builder: &tauri_specta::Builder<tauri::Wry>) {
    use specta_typescript::Typescript;
    // Only export for dev/test runs started from src-tauri (cargo run / cargo
    // test). A bundled debug app launched from another cwd must never mutate
    // an unrelated `../src/lib/bindings.ts` path outside the repository.
    let from_crate_dir = std::env::current_dir()
        .ok()
        .and_then(|c| c.file_name().map(|n| n == "src-tauri"))
        .unwrap_or(false);
    if !cfg!(test) && !from_crate_dir {
        return;
    }
    let exporter = Typescript::default()
        .header("// @ts-nocheck\n")
        .bigint(specta_typescript::BigIntExportBehavior::Number);
    let path = bindings_path();
    if let Err(e) = builder.export(exporter, &path) {
        // 测试里导出失败必须让测试挂掉:CI 靠「跑完测试后 bindings.ts 无 diff」判断
        // 类型没漂移,静默失败会读到旧文件而假绿。
        if cfg!(test) {
            panic!("[specta] failed to export TS bindings: {e}");
        }
        eprintln!("[specta] failed to export TS bindings: {e}");
    }
}

#[cfg(all(test, feature = "desktop", debug_assertions))]
mod specta_export_tests {
    /// Smoke test: 全量 export 后 bindings.ts 里应该有覆盖每个域的代表性 type
    /// 和 fn。在 CI/本地 cargo test 时自动重新生成 bindings.ts,前端 tsc 就能
    /// 接到最新结果。
    #[test]
    fn full_export_covers_all_domains() {
        super::export_ts_bindings(&super::build_specta());
        let content = std::fs::read_to_string(super::bindings_path())
            .expect("bindings.ts should be generated by export_ts_bindings()");

        assert!(
            !content.contains("export type TAURI_CHANNEL"),
            "recording must use Tauri's Channel, not a null placeholder"
        );
        // 代表性 types(每个域至少 1 个)
        for ty in [
            "PetSettings",
            "ClipboardSettings",
            "ProviderView",
            "GatewaySettings",
            "RouteProfileView",
            "RequestLogListItem",
            "SessionListItem",
            "LiveSessionView",
            "CheckReport",
            "ModelPricing",
            "GatewayAuthSettings",
            "CodexConfigStatus",
            "CodexApplyConfigResult", // 旧名 ApplyConfigResult 会冲突的兜底
            "ClaudeCodeApplyConfigResult",
            "GeminiCliApplyConfigResult",
            "AtomCodeApplyConfigResult",
            "OpenCodeApplyConfigResult",
            "KimiCliApplyConfigResult",
            "GrokBuildApplyConfigResult",
            "DeepSeekHarnessApplyConfigResult",
            "InstructionsStatus",
            "Skill",
            "McpServer",
            "AppError",
            "CleanupScanProgress",
            "CleanupPlanFinished",
        ] {
            assert!(content.contains(ty), "missing type {ty}");
        }

        assert!(
            !content.contains("export type TAURI_CHANNEL"),
            "recording must use Tauri's Channel, not a null placeholder"
        );

        // 代表性 commands
        for cmd in [
            "getPetSettings",
            "clipboardStatus",
            "clipboardSetEnabled",
            "listProviders",
            "startGateway",
            "listRouteProfiles",
            "applyRouteTemplate",
            "listRequestLogs",
            "sessionList",
            "sessionRead",
            "sessionLevelerAttach",
            "runHealthCheck",
            "listModelPricing",
            "detectCodexConfig",
            "cleanupScanStart",
            "cleanupPlanCreate",
            "cleanupHistoryList",
        ] {
            assert!(content.contains(cmd), "missing command {cmd}");
        }
    }
}

/// 把网关活动变化推给界面。高并发时变化很密,合并成最多每 200ms 推一次;
/// 界面收到后重新读后端状态,事件本身不带数据,漏掉中间几次不影响正确性。
#[cfg(feature = "desktop")]
fn forward_gateway_activity(handle: tauri::AppHandle) {
    use tauri_specta::Event;
    tauri::async_runtime::spawn(async move {
        let mut changes = gateway::activity::subscribe();
        while changes.changed().await.is_ok() {
            let revision = *changes.borrow_and_update();
            if let Err(e) = app::events::GatewayActivityChanged(revision as u32).emit(&handle) {
                tracing::warn!(error = %e, "push gateway activity to UI failed");
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
#[cfg(feature = "desktop")]
pub fn run() {
    // 同一份 specta builder 用两次:dev export TS + setup 阶段 mount_events
    // (后者注册 EventRegistry,让 PetXxx{..}.emit(&app) 不 panic)。
    let specta_builder = build_specta();
    #[cfg(debug_assertions)]
    export_ts_bindings(&specta_builder);
    let invoke_handler = specta_builder.invoke_handler();

    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(|app| app::quit::app_menu(app, is_chinese_locale()));
    #[cfg(any(feature = "clipboard-history", feature = "screenshot"))]
    let builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());
    builder
        // 宠物原生右键菜单(show_pet_context_menu)的事件走全局 handler。
        // tray menu 的事件被 TrayIconBuilder::on_menu_event 优先接走,
        // 所以这里只处理 pet_ 前缀。
        .on_menu_event(|app, event| {
            let id = event.id().as_ref().to_string();

            // 动态: pet_switch:<pet_type>
            if let Some(pet_type) = id.strip_prefix("pet_switch:") {
                let pet_type = pet_type.to_string();
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let state: tauri::State<'_, AppState> = app_handle.state();
                    let input = crate::models::pet::UpdatePetSettingsInput {
                        pet_type: Some(pet_type),
                        ..Default::default()
                    };
                    let _ = commands::update_pet_settings(input, app_handle.clone(), state);
                });
                return;
            }

            match id.as_str() {
                app::quit::MENU_ID => app::quit::request(app),
                "pet_start_gateway" => {
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state: tauri::State<'_, AppState> = app_handle.state();
                        let _ = commands::start_gateway(app_handle.clone(), state).await;
                    });
                }
                "pet_stop_gateway" => {
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state: tauri::State<'_, AppState> = app_handle.state();
                        let _ = commands::stop_gateway(app_handle.clone(), state).await;
                    });
                }
                "pet_restart_gateway" => {
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state: tauri::State<'_, AppState> = app_handle.state();
                        let _ = commands::restart_gateway(app_handle.clone(), state).await;
                    });
                }
                "pet_toggle_click_through" => {
                    let state: tauri::State<'_, AppState> = app.state();
                    let new_value = {
                        let mut lock = match state.pet_click_through.lock() {
                            Ok(l) => l,
                            Err(_) => return,
                        };
                        *lock = !*lock;
                        *lock
                    };
                    let _ = PetClickThroughChanged(new_value).emit(app);
                }
                "pet_cc_hook" => {
                    // 读当前态取反,写 CC Notification hook。完全不碰 env。
                    let new_value = !crate::tools::claude_code::cc_hook_enabled();
                    if let Err(e) = crate::tools::claude_code::set_cc_hook(new_value) {
                        eprintln!("[cc-notify] set_cc_hook({new_value}) failed: {e}");
                        // 用户是点菜单触发的,失败必须让用户看到:宠物气泡提示。
                        let bubble = app::events::PetBubble {
                            text: format!("Claude Code status hook failed: {e}"),
                            text_zh: Some(format!("Claude Code 状态提醒设置失败:{e}")),
                            r#type: "error".into(),
                        };
                        if let Err(emit_err) = bubble.emit_to(app, "pet") {
                            eprintln!("[cc-notify] emit failure bubble failed: {emit_err}");
                        }
                    }
                }
                "pet_open_settings" => {
                    let _ = commands::pet_open_settings(app.clone());
                }
                "pet_open_gateway" => {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.unminimize();
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                    let _ = PetOpenGateway.emit(app);
                }
                "pet_open_logs" => {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.unminimize();
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                    let _ = PetOpenLogs.emit(app);
                }
                "pet_reset_memory" => {
                    let state: tauri::State<'_, AppState> = app.state();
                    let _ = commands::save_pet_memory("{}".into(), app.clone(), state);
                    let _ = PetMemoryReset.emit(app);
                }
                "pet_hide" => change_pet_visibility(app, false),
                _ => {}
            }
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            // 注册 tauri-specta 事件 registry。Event::emit 全依赖这一步,
            // 漏掉会运行时 panic "EventRegistry not found in Tauri state"。
            specta_builder.mount_events(app);
            forward_gateway_activity(app.handle().clone());

            // CC Notification hook 的本地接收端,收到后同步桌宠并按状态发系统通知。
            crate::app::cc_notify::spawn(app.handle().clone());

            // 数据目录 / 数据库打不开(被锁、损坏、无权限)时不 panic:写启动错误日志、
            // 输出 stderr、macOS 弹原生提示,然后以非零码退出。
            let app_data_dir = match app.path().app_data_dir() {
                Ok(dir) => dir,
                Err(e) => fatal_startup_error(app, "resolve app data directory", &e.to_string()),
            };
            // Optional build-time isolation for standalone acceptance
            // candidates; normal builds leave this unset and keep Tauri's
            // default app data directory.
            let app_data_dir = match option_env!("MUXLAYER_DATA_DIR_ID") {
                Some(id) if !id.trim().is_empty() => app
                    .path()
                    .home_dir()
                    .map(|home| {
                        home.join("Library")
                            .join("Application Support")
                            .join(id.trim())
                    })
                    .unwrap_or(app_data_dir),
                _ => app_data_dir,
            };

            #[cfg(feature = "clipboard-history")]
            {
                use std::sync::Arc;
                let clipboard_dir = app_data_dir.join("clipboard");
                match clipboard::ClipboardRuntime::new(clipboard_dir) {
                    Ok(runtime) => {
                        let shared = Arc::new(runtime);
                        app.manage(shared.clone());
                        if let Err(e) = shared.start(app.handle()) {
                            eprintln!(
                                "[clipboard] failed to start: {} {}",
                                e.message,
                                e.detail.unwrap_or_default()
                            );
                        }

                    }
                    Err(e) => {
                        eprintln!(
                            "[clipboard] init failed: {} {}",
                            e.message,
                            e.detail.unwrap_or_default()
                        );
                    }
                }
            }

            #[cfg(feature = "screenshot")]
            screenshot::setup(app.handle(), app_data_dir.join("screenshot.json"));

            let pool = match storage::db::init_database(&app_data_dir) {
                Ok(pool) => pool,
                Err(e) => fatal_startup_error(
                    app,
                    "open database",
                    &format!("{} ({})", e.message, app_data_dir.display()),
                ),
            };

            let wake = crate::wake::WakeManager::new();
            if let Ok(conn) = pool.get() {
                if let Ok(settings) = storage::gateway_settings::get(&conn) {
                    wake.set_config(commands::gateway::wake_config_from_settings(&settings));
                }
            }
            wake.start();

            let state = AppState {
                db: pool,
                gateway_runtime: Arc::new(Mutex::new(GatewayRuntimeState::default())),
                wake: wake.clone(),
                pet_click_through: Arc::new(Mutex::new(false)),
            };

            let cleanup_db = state.db.clone();
            let session_sync_db = state.db.clone();
            let session_host_db = state.db.clone();
            if let Err(e) = session_host::leveler_shared().use_ledger(state.db.clone()) {
                eprintln!("[session-host] operation ledger is unavailable: {e}");
            }
            let health_probe_db = state.db.clone();
            let cost_alert_db = state.db.clone();
            let cleanup_pool = state.db.clone();
            app.manage(state);
            app.manage(app::quit::QuitGuard::default());
            {
                match cleanup::CleanupManager::new(
                    app.handle().clone(),
                    cleanup_pool,
                    app_data_dir.clone(),
                ) {
                    Ok(manager) => {
                        app.manage(manager);
                    }
                    Err(e) => eprintln!("[cleanup] failed to initialize: {}", e.message),
                }
            }

            // Start the loopback proxy with the desktop, even if the Network
            // tab is never opened. start_background honors an explicit opt-out.
            // Restoring an approved system extension requires separate intent.
            {
                let network_manager =
                    app::network::NetworkManager::open(app_data_dir.join("network"));
                let service = network_manager.service();
                app.manage(network_manager);
                match service {
                    Ok(service) => {
                        let handle = app.handle().clone();
                        tauri::async_runtime::spawn(async move {
                            service.start_background().await;
                            let manager = handle.state::<app::network::NetworkManager>();
                            crate::app::commands::network::restore_transparent_host_after_connect(
                                &service,
                                &manager.lifecycle,
                            )
                            .await;
                        });
                    }
                    Err(error) => {
                        eprintln!(
                            "[network] failed to initialize Network Center: {} {}",
                            error.message,
                            error.detail.unwrap_or_default()
                        );
                    }
                }
            }

            {
                let wake = wake.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        wake.tick();
                    }
                });
            }

            // ── Ensure local access token exists ──
            let _ = security::local_token::ensure_token();

            // ── Periodic log cleanup ──
            {
                let db = cleanup_db;
                tauri::async_runtime::spawn(async move {
                    // 启动后第一轮(清理之后)顺带回填历史 NULL cost:大库全表扫描不能放在
                    // setup 里挡启动。回填幂等,每次启动都会重试直到没有可补的行。
                    let mut backfill_pending = true;
                    loop {
                        // DELETE(以及偶发的 VACUUM)是阻塞 IO,放到阻塞线程池,不占 async worker。
                        let task_db = db.clone();
                        let outcome = tauri::async_runtime::spawn_blocking(move || {
                            let conn = task_db
                                .get()
                                .map_err(|e| format!("db get failed: {e}"))?;
                            let days = storage::gateway_settings::get(&conn)
                                .map(|s| s.log_retention_days)
                                .unwrap_or(14);
                            storage::request_logs::cleanup_older_than(&conn, days)
                                .map(|n| (n, days))
                                .map_err(|e| format!("{} {}", e.message, e.detail.unwrap_or_default()))
                        })
                        .await;
                        match outcome {
                            Ok(Ok((n, days))) if n > 0 => {
                                eprintln!("[log-cleanup] Cleaned up {n} old request logs (retention: {days} days)");
                            }
                            Ok(Ok(_)) => {}
                            Ok(Err(e)) => eprintln!("[log-cleanup] cleanup failed: {e}"),
                            Err(e) => eprintln!("[log-cleanup] cleanup task failed: {e}"),
                        }
                        if std::mem::take(&mut backfill_pending) {
                            let task_db = db.clone();
                            let outcome = tauri::async_runtime::spawn_blocking(move || {
                                let conn = task_db
                                    .get()
                                    .map_err(|e| format!("db get failed: {e}"))?;
                                storage::pricing::backfill_costs(&conn)
                                    .map_err(|e| format!("{} {}", e.message, e.detail.unwrap_or_default()))
                            })
                            .await;
                            match outcome {
                                Ok(Ok(n)) if n > 0 => eprintln!("[cost-backfill] Filled cost for {n} request logs"),
                                Ok(Ok(_)) => {}
                                Ok(Err(e)) => eprintln!("[cost-backfill] backfill failed: {e}"),
                                Err(e) => eprintln!("[cost-backfill] backfill task failed: {e}"),
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                    }
                });
            }

            // ── Periodic client session log sync ──
            // 启动 5 秒后同步一次，之后每小时一次。从 Claude / Codex / Gemini 本地
            // 日志增量扫出 token 用量，写入 request_logs（source='*_session'），
            // 让绕过网关的请求也能在 Dashboard 和 Logs 里看到。
            crate::session_sync::periodic::spawn(session_sync_db);

            // Session Host 只读扫描。失败只记日志，不挡住两个 Gateway 启动。
            crate::session_host::spawn(session_host_db, app_data_dir.clone());

            // ── 后台主动健康探测 ──
            // 默认关（gateway_settings.health_probe_enabled）；开启后每 10 分钟对启用
            // 的 provider 发 1-token 探测，结果写 provider_runtime_status.last_probe_*，
            // 仅用于展示，不影响路由。
            crate::diagnostics::health_probe::spawn(health_probe_db);

            // ── 后台成本预警 ──
            // 默认关（gateway_settings.cost_alert_enabled）；开启后每 30 分钟检查今日花费，
            // 超过 cost_alert_threshold（USD）时发系统通知 + 桌宠气泡，当天去重。
            crate::diagnostics::cost_alert::spawn(cost_alert_db, app.handle().clone());

            // ── System Tray ──
            setup_tray(app)?;

            // ── Unified Gateway startup ──
            // The bundled CLI is installed to a stable per-user path first, then
            // the two independent gateways are started according to their own
            // settings. A failure in one never blocks the other.
            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    match tauri::async_runtime::spawn_blocking(
                        crate::app::bundled_cli::ensure_for_startup,
                    )
                    .await
                    {
                        Ok(Ok(Some(path))) => {
                            eprintln!("[gateway-manager] managed CLI: {}", path.display())
                        }
                        Ok(Ok(None)) => {}
                        Ok(Err(error)) => {
                            eprintln!("[gateway-manager] managed CLI unavailable: {error}")
                        }
                        Err(error) => eprintln!("[gateway-manager] managed CLI task failed: {error}"),
                    }
                    // Small delay to let app fully initialize.
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    crate::app::gateway_manager::start_enabled(app_handle).await;
                });
            }

            // ── Desktop Pet Window ──
            {
                let state: &AppState = app.state::<AppState>().inner();
                let pet_settings = state.db.get()
                    .ok()
                    .and_then(|conn| storage::pet_settings::get(&conn).ok());

                let pet_visible = pet_settings.as_ref().map(|s| s.visible).unwrap_or(false);
                let saved_x = pet_settings.as_ref().map(|s| s.pos_x).unwrap_or(PET_DEFAULT_X);
                let saved_y = pet_settings.as_ref().map(|s| s.pos_y).unwrap_or(PET_DEFAULT_Y);
                let monitors = app.available_monitors().unwrap_or_default();
                let (pos_x, pos_y) = normalized_pet_position(&monitors, saved_x, saved_y);

                let mut builder = WebviewWindowBuilder::new(
                    app,
                    "pet",
                    tauri::WebviewUrl::App("index.html".into()),
                )
                .title("MuxLayer Pet")
                .inner_size(PET_WIDTH, PET_HEIGHT)
                .decorations(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .visible(pet_visible);

                // 全平台透明窗口。macOS 上 NSWindow 的 contentView 仍可能带浅色
                // fill(尤其系统"减少透明度"开时),显式叠一层 RGBA(0,0,0,0) 把
                // 底色彻底打掉;Windows 见下面 shadow 的说明。
                builder = builder
                    .transparent(true)
                    .background_color(tauri::window::Color(0, 0, 0, 0));

                // 从其他应用点桌宠时，第一次点击也要送到气泡和宠物本体。
                #[cfg(target_os = "macos")]
                {
                    builder = builder.accept_first_mouse(true);
                }

                // Windows:无边框 + 透明窗口必须显式关 DWM 阴影,否则 DWM 会给
                // 窗口垫一层不透明底,WebView2 默认白底直接露出来。
                //
                // 历史:v1.2.2 试过 transparent 失败,当时归因为 WebView2 环境
                // (runtime 版本/系统透明效果开关),退成显式深色卡片
                // (#1C1A18)。但用户实测连深色 background_color 都画成白的——
                // 说明问题在窗口合成层而非取色:builder 从未设置过 shadow,
                // 默认开启的 DWM 阴影 + transparent 的组合才是白底根因。
                // (Evergreen WebView2 自动更新,2022+ 的 runtime 都支持
                // 透明背景色,当年怀疑的 ① 在 2026 已不成立。)
                #[cfg(target_os = "windows")]
                {
                    builder = builder.shadow(false);
                }

                // Restore saved position
                builder = builder.position(pos_x, pos_y);

                if let Err(e) = builder.build() {
                    eprintln!("[pet] Failed to create pet window: {e}");
                }
            }

            // ── Close-to-tray: hide window on close ──
            // 主窗口缺失不是致命错误(全局 on_window_event 也会拦截关闭),只告警。
            match app.get_webview_window("main") {
                Some(window) => window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                    }
                }),
                None => eprintln!("[setup] main window not found; close-to-tray handler not installed"),
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(any(feature = "screenshot", feature = "clipboard-history"))]
            if matches!(window.label(), "main" | "clipboard-settings")
                && matches!(
                    event,
                    tauri::WindowEvent::Focused(false)
                        | tauri::WindowEvent::CloseRequested { .. }
                        | tauri::WindowEvent::Destroyed
                )
            {
                if let Err(e) = shortcuts::end_recording(window.label()) {
                    eprintln!("[shortcuts] {e}");
                }
            }
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let label = window.label();
                    if label == "clipboard-settings" || label.starts_with("shot-") {
                        return;
                    }
                    if label == "pet" {
                        api.prevent_close();
                        change_pet_visibility(window.app_handle(), false);
                        return;
                    }
                    if label == "clipboard" {
                        api.prevent_close();
                        let _ = window.hide();
                        return;
                    }
                    api.prevent_close();
                    let _ = window.hide();
                }
                #[cfg(all(feature = "clipboard-history", not(target_os = "macos")))]
                tauri::WindowEvent::Focused(false) if window.label() == "clipboard" => {
                    let _ = clipboard::window::hide_panel_if_not_pinned(window.app_handle());
                }
                _ => {}
            }
        })
        // 命令清单只维护一份(build_specta 的 collect_commands!),同时驱动
        // TS bindings 导出和运行时 invoke 分发,不会再出现两份清单不同步。
        .invoke_handler(invoke_handler)
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // Deep links (`muxlayer://install-config?url=...`) are delivered
            // through the macOS open-URL event; queue them so cold starts do
            // not lose the link and emit for an already-open UI.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &_event {
                if let Some(network) = _app.try_state::<app::network::NetworkManager>() {
                    for url in urls {
                        if url.scheme() == "muxlayer" {
                            let raw = url.as_str().to_owned();
                            network.queue_deeplink(raw.clone());
                            use tauri::Emitter;
                            let _ = _app.emit("network://deeplink", raw);
                        }
                    }
                }
            }
            // Every quit path (menu, Cmd+Q, Dock, AppleScript quit) passes
            // through these events; restoring the system proxy and stopping
            // the network listener is idempotent.
            if matches!(
                _event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                crate::app::transparent_host::stop_cached("");
                if let Some(network) = _app.try_state::<app::network::NetworkManager>() {
                    if let Ok(service) = network.service() {
                        let report = service.shutdown_cleanup_blocking();
                        if report.proxy.attempted && !report.proxy.restored {
                            eprintln!("[network] exit restore pending: {}", report.detail);
                        }
                    }
                }
            }
            if let tauri::RunEvent::Exit = _event {
                // 只关掉本客户端的订阅。不取消用户的 CodeLeveler 任务，也不停 Runtime。
                let _ = crate::session_host::leveler_shared().shutdown();
                #[cfg(feature = "clipboard-history")]
                if let Some(runtime) = _app.try_state::<std::sync::Arc<clipboard::ClipboardRuntime>>() {
                    runtime.stop_all();
                }
            }
            // Re-show window when clicking Dock icon on macOS
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                if let Some(window) = _app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        });
}

/// 启动期致命错误的日志文本(纯函数,便于测试)。
#[cfg(feature = "desktop")]
fn startup_failure_message(stage: &str, detail: &str) -> String {
    format!(
        "[{}] MuxLayer failed to start: cannot {stage}: {detail}\n",
        chrono::Utc::now().to_rfc3339()
    )
}

/// 把启动错误追加写到 `dir/startup-error.log`,返回日志路径。
#[cfg(feature = "desktop")]
fn write_startup_error_log(
    dir: &std::path::Path,
    message: &str,
) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let path = dir.join("startup-error.log");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.write_all(message.as_bytes())?;
    Ok(path)
}

/// 启动期致命错误:不 panic。依次写日志(应用日志目录,不可用时退到临时目录)、
/// 输出 stderr、macOS 上用 osascript 弹原生提示(Tauri 核心没有消息框 API,
/// 不为此新增 dialog 插件 / rfd 依赖),最后以退出码 1 退出。
#[cfg(feature = "desktop")]
fn fatal_startup_error(app: &tauri::App, stage: &str, detail: &str) -> ! {
    let message = startup_failure_message(stage, detail);
    eprint!("{message}");
    let log_dir = app
        .path()
        .app_log_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("MuxLayer"));
    let log_note = match write_startup_error_log(&log_dir, &message) {
        Ok(path) => format!("Details were written to {}", path.display()),
        Err(e) => {
            eprintln!("[setup] cannot write startup error log: {e}");
            String::new()
        }
    };
    #[cfg(target_os = "macos")]
    {
        let text = format!("MuxLayer failed to start: cannot {stage}.\n\n{detail}\n\n{log_note}");
        let script = format!(
            "display alert \"MuxLayer\" message {} as critical",
            apple_script_string(&text)
        );
        if let Err(e) = std::process::Command::new("osascript")
            .arg("-e")
            .arg(script)
            .status()
        {
            eprintln!("[setup] cannot show startup error dialog: {e}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = &log_note;
    }
    std::process::exit(1)
}

/// AppleScript 字符串字面量转义。
#[cfg(all(feature = "desktop", any(target_os = "macos", test)))]
fn apple_script_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(feature = "desktop")]
pub fn is_chinese_locale_pub() -> bool {
    is_chinese_locale()
}

#[cfg(feature = "desktop")]
fn is_chinese_locale() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .any(|value| locale_value_is_chinese(&value))
        || macos_system_locale_is_chinese()
}

#[cfg(feature = "desktop")]
fn locale_value_is_chinese(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.starts_with("zh") || value.contains("zh-hans") || value.contains("zh-hant")
}

#[cfg(all(feature = "desktop", target_os = "macos"))]
fn macos_system_locale_is_chinese() -> bool {
    fn defaults_value(key: &str) -> Option<String> {
        let output = std::process::Command::new("defaults")
            .args(["read", "-g", key])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }

    defaults_value("AppleLocale")
        .or_else(|| defaults_value("AppleLanguages"))
        .map(|value| locale_value_is_chinese(&value))
        .unwrap_or(false)
}

#[cfg(all(feature = "desktop", not(target_os = "macos")))]
fn macos_system_locale_is_chinese() -> bool {
    false
}

#[cfg(feature = "desktop")]
fn setup_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let zh = is_chinese_locale();
    // Build a minimal placeholder menu; `app::tray::refresh_tray` rebuilds
    // it with dynamic items (active provider, today count, switch submenu)
    // immediately after the tray is registered.
    let show = MenuItemBuilder::with_id(
        "show",
        if zh {
            "显示 MuxLayer"
        } else {
            "Show MuxLayer"
        },
    )
    .build(app)?;
    let quit = MenuItemBuilder::with_id("quit", if zh { "退出" } else { "Quit" }).build(app)?;
    let placeholder_menu = MenuBuilder::new(app)
        .item(&show)
        .separator()
        .item(&quit)
        .build()?;

    let _tray = TrayIconBuilder::with_id(app::tray::TRAY_ID)
        .icon(
            app.default_window_icon()
                .ok_or("default window icon missing from bundle")?
                .clone(),
        )
        .tooltip("MuxLayer")
        .menu(&placeholder_menu)
        .on_menu_event(move |app, event| {
            let id = event.id().as_ref().to_string();
            // Dynamic id: switch_active:<provider_id>
            if id.starts_with("switch_active:") {
                app::tray::handle_switch_active(app, &id);
                return;
            }
            if let Some(selection) = id.strip_prefix("network_target:") {
                app::tray::handle_network_target(app, selection);
                return;
            }
            match id.as_str() {
                action
                    if action.starts_with("network_mode:")
                        || matches!(
                            action,
                            "network_disconnect"
                                | "network_start_service"
                                | "network_stop_takeover"
                        ) =>
                {
                    app::tray::handle_network_action(app, &id);
                }
                "show" => {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
                "start_gateway" => {
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state: tauri::State<'_, AppState> = app_handle.state();
                        let _ = commands::start_gateway(app_handle.clone(), state).await;
                    });
                }
                "stop_gateway" => {
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state: tauri::State<'_, AppState> = app_handle.state();
                        let _ = commands::stop_gateway(app_handle.clone(), state).await;
                    });
                }
                "restart_gateway" => {
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state: tauri::State<'_, AppState> = app_handle.state();
                        let _ = commands::restart_gateway(app_handle.clone(), state).await;
                    });
                }
                "toggle_wake_enabled" | "toggle_wake_request_control" | "toggle_wake_display" => {
                    app::tray::handle_wake_toggle(app, &id);
                }
                #[cfg(feature = "screenshot")]
                "screenshot" => screenshot::trigger(app),
                #[cfg(feature = "clipboard-history")]
                "clipboard_panel" => {
                    if let Some(runtime) =
                        app.try_state::<std::sync::Arc<clipboard::ClipboardRuntime>>()
                    {
                        runtime.toggle_panel(app);
                    }
                }
                #[cfg(feature = "clipboard-history")]
                "clipboard_pause" => {
                    if let Some(runtime) =
                        app.try_state::<std::sync::Arc<clipboard::ClipboardRuntime>>()
                    {
                        let result = runtime.read_settings().and_then(|s| {
                            runtime.apply_settings(
                                clipboard::ClipboardSettingsPatch {
                                    expected_revision: Some(s.revision),
                                    pause_until: Some(if s.pause_until.is_some() {
                                        None
                                    } else {
                                        Some("manual".into())
                                    }),
                                    ..Default::default()
                                },
                                app,
                            )
                        });
                        if let Err(e) = result {
                            eprintln!("[clipboard] pause failed: {}", e.message)
                        }
                    }
                }
                #[cfg(feature = "clipboard-history")]
                "clipboard_settings" => {
                    if let Some(runtime) =
                        app.try_state::<std::sync::Arc<clipboard::ClipboardRuntime>>()
                    {
                        let _ = runtime.open_settings(app);
                    }
                }
                "toggle_pet" => {
                    if let Some(pet_win) = app.get_webview_window("pet") {
                        match pet_win.is_visible() {
                            Ok(visible) => change_pet_visibility(app, !visible),
                            Err(err) => tracing::warn!("Failed to check pet visibility: {err}"),
                        }
                    }
                }
                "toggle_pet_click_through" => {
                    // 穿透只改变鼠标行为，不重新打开已隐藏的桌宠。
                    let state: tauri::State<'_, AppState> = app.state();
                    let new_value = {
                        let mut lock = match state.pet_click_through.lock() {
                            Ok(l) => l,
                            Err(_) => return,
                        };
                        *lock = !*lock;
                        *lock
                    };
                    let _ = PetClickThroughChanged(new_value).emit(app);
                }
                "quit" => app::quit::request(app),
                _ => {}
            }
        })
        .build(app)?;

    // Paint the dynamic menu (active provider, today count, switch submenu)
    // immediately, then kick off the 30 s periodic refresh.
    app::tray::refresh_tray(app.handle());
    app::tray::start_periodic_refresh(app.handle().clone());

    Ok(())
}

#[cfg(test)]
pub(crate) mod test_utils {
    use std::sync::Mutex;

    /// Global filesystem lock for tests that modify HOME or write to token/config files.
    /// Prevents parallel tests from clobbering each other's temp directories.
    pub static FS_LOCK: Mutex<()> = Mutex::new(());

    pub fn setup_temp_home() -> std::path::PathBuf {
        let temp = std::env::temp_dir().join(format!(
            "agentgate_test_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        std::env::set_var("HOME", &temp);
        temp
    }

    pub fn cleanup(temp: &std::path::PathBuf) {
        let _ = std::fs::remove_dir_all(temp);
    }

    /// 模拟 Windows 式环境跑闭包:HOME 不存在、只有 USERPROFILE。
    /// 持 FS_LOCK 与其他动 HOME 的测试互斥;RAII 恢复原 env,闭包 panic 也不泄漏。
    pub fn with_windows_style_home<F: FnOnce(&std::path::Path)>(f: F) {
        struct EnvRestore {
            home: Option<String>,
            profile: Option<String>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match &self.home {
                    Some(h) => std::env::set_var("HOME", h),
                    None => std::env::remove_var("HOME"),
                }
                match &self.profile {
                    Some(p) => std::env::set_var("USERPROFILE", p),
                    None => std::env::remove_var("USERPROFILE"),
                }
            }
        }
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = EnvRestore {
            home: std::env::var("HOME").ok(),
            profile: std::env::var("USERPROFILE").ok(),
        };
        let fake = std::env::temp_dir().join("agentgate_fake_userprofile");
        std::env::remove_var("HOME");
        std::env::set_var("USERPROFILE", &fake);
        f(&fake);
    }
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn startup_error_log_is_written_and_appended() {
        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("logs");
        let msg = startup_failure_message("open database", "database is locked");
        assert!(msg.contains("cannot open database: database is locked"));
        let path = write_startup_error_log(&log_dir, &msg).unwrap();
        write_startup_error_log(&log_dir, "second\n").unwrap();
        let content = std::fs::read_to_string(path).unwrap();
        assert!(content.contains("database is locked"));
        assert!(content.ends_with("second\n"));
    }

    #[test]
    fn apple_script_string_escapes_quotes_and_backslashes() {
        assert_eq!(apple_script_string(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn locale_value_is_chinese_zh_cn() {
        assert!(locale_value_is_chinese("zh_CN.UTF-8"));
    }

    #[test]
    fn locale_value_is_chinese_zh_hans() {
        assert!(locale_value_is_chinese("zh-Hans"));
    }

    #[test]
    fn locale_value_is_chinese_zh_hant() {
        assert!(locale_value_is_chinese("zh-Hant"));
    }

    #[test]
    fn locale_value_is_not_chinese_en() {
        assert!(!locale_value_is_chinese("en_US.UTF-8"));
    }

    #[test]
    fn locale_value_is_not_chinese_ja() {
        assert!(!locale_value_is_chinese("ja_JP.UTF-8"));
    }

    #[test]
    fn locale_value_case_insensitive() {
        assert!(locale_value_is_chinese("ZH_CN"));
        assert!(locale_value_is_chinese("Zh-Hans"));
    }
}
