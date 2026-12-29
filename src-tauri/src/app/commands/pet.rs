use tauri::{Manager, State};
use tauri_specta::Event;

use crate::app::events::{PetClickThroughChanged, PetOpenSettings, PetSettingsChanged};
use crate::app::pet_gate::{PetPresence, PetProactiveStatus};
use crate::app::state::AppState;
use crate::errors::AppError;
use crate::storage;

// ── Pet Commands ──────────────────────────────────────────────

#[tauri::command]
#[specta::specta]
pub fn get_pet_settings(
    state: State<'_, AppState>,
) -> Result<crate::models::pet::PetSettings, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    storage::pet_settings::get(&conn)
}

#[tauri::command]
#[specta::specta]
pub fn update_pet_settings(
    input: crate::models::pet::UpdatePetSettingsInput,
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::models::pet::PetSettings, AppError> {
    let result = save_pet_settings(&state.db, input)?;
    if let Err(err) = PetSettingsChanged(result.clone()).emit(&app_handle) {
        tracing::warn!("Failed to notify windows of pet settings: {err}");
    }
    Ok(result)
}

/// 改宠物设置的唯一入口。隐藏或关掉主动调用时,先存设置再取消在途请求
/// (顺序的原因见 `PetGate::proactive`)。存失败也取消:用户要的是让它停。
fn save_pet_settings(
    db: &crate::storage::db::DbPool,
    input: crate::models::pet::UpdatePetSettingsInput,
) -> Result<crate::models::pet::PetSettings, AppError> {
    let gate = crate::app::pet_gate::shared();
    let stops = input.visible == Some(false) || input.proactive_enabled == Some(false);
    let turns_on = input.proactive_enabled == Some(true);
    let result = db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))
        .and_then(|conn| {
            let was_on = storage::pet_settings::get(&conn)?.proactive_enabled;
            let saved = storage::pet_settings::update(&conn, input)?;
            if turns_on && !was_on {
                gate.forget_failures();
            }
            Ok(saved)
        });
    if stops {
        gate.cancel_proactive();
    }
    result
}

fn pet_presence(
    app_handle: &tauri::AppHandle,
    db: &crate::storage::db::DbPool,
) -> Result<PetPresence, AppError> {
    let conn = db.get().map_err(|_| AppError::internal("DB lock failed"))?;
    let settings = storage::pet_settings::get(&conn)?;
    drop(conn);
    // 设置和窗口都说可见才算:窗口已经藏起来、设置还没存上的瞬间也不能发。
    let window_visible = app_handle
        .get_webview_window("pet")
        .is_some_and(|window| window.is_visible().unwrap_or(false));
    Ok(PetPresence {
        proactive_enabled: settings.proactive_enabled,
        visible: settings.visible && window_visible,
    })
}

#[tauri::command]
#[specta::specta]
pub fn set_pet_visible(
    visible: bool,
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::models::pet::PetSettings, AppError> {
    let window = app_handle.get_webview_window("pet");
    // 即使原生窗口隐藏失败，也要保存关闭状态并取消在途的主动调用。
    let hidden = if visible {
        let pet = window.ok_or_else(|| AppError::internal("pet window not found"))?;
        crate::move_pet_to_visible_area(&app_handle, &pet);
        pet.show()
            .map_err(|e| AppError::internal(format!("Failed to show pet: {e}")))?;
        let _ = pet.set_focus();
        Ok(())
    } else {
        window.map_or(Ok(()), |pet| pet.hide())
    };
    let saved = update_pet_settings(
        crate::models::pet::UpdatePetSettingsInput {
            visible: Some(visible),
            ..Default::default()
        },
        app_handle,
        state,
    )?;
    hidden.map_err(|e| AppError::internal(format!("Failed to hide pet: {e}")))?;
    Ok(saved)
}

/// 网关最近一次报错。不算宠物自己的请求:否则它的失败会被当成新错误,再触发一次调用。
fn last_gateway_error(conn: &rusqlite::Connection) -> Option<serde_json::Value> {
    conn.query_row(
        "SELECT error_message, provider, timestamp FROM request_logs
         WHERE error_message IS NOT NULL AND error_message != ''
           AND COALESCE(client, '') != 'Pet'
         ORDER BY timestamp DESC LIMIT 1",
        [],
        |row| {
            let msg: String = row.get(0)?;
            let provider: Option<String> = row.get(1)?;
            let ts: String = row.get(2)?;
            Ok(serde_json::json!({ "message": msg, "provider": provider, "timestamp": ts }))
        },
    )
    .ok()
}

/// 轻量版:只返回 state + last_error,**不**做全表 stats 聚合。
/// 给 10s 轮询用,频次高所以必须便宜。
/// last_error 走 idx_request_logs_timestamp 索引,O(log n) 几乎免费。
/// stats 数据用单独的 `get_pet_gateway_state`(原命令)在 30 分钟 stats bubble 触发前调一次。
#[tauri::command]
#[specta::specta]
pub fn get_pet_gateway_state_lite(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, AppError> {
    let (running, active_count) = {
        let runtime = state
            .gateway_runtime
            .lock()
            .map_err(|_| AppError::internal("Runtime lock failed"))?;
        let count = runtime
            .active_requests
            .as_ref()
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            .unwrap_or(0);
        (runtime.running, count)
    };

    let gw_state = if !running {
        "stopped"
    } else if active_count > 0 {
        "active"
    } else {
        "running"
    };

    let last_error = if running {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        last_gateway_error(&conn)
    } else {
        None
    };

    Ok(serde_json::json!({
        "state": gw_state,
        // 并发请求数——前端按档位放大弹跳强度(活跃强度分级)。
        "active_count": active_count,
        "last_error": last_error,
    }))
}

#[tauri::command]
#[specta::specta]
pub fn get_pet_gateway_state(state: State<'_, AppState>) -> Result<serde_json::Value, AppError> {
    let (running, active, runtime_host, runtime_port) = {
        let runtime = state
            .gateway_runtime
            .lock()
            .map_err(|_| AppError::internal("Runtime lock failed"))?;
        let active = runtime
            .active_requests
            .as_ref()
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed) > 0)
            .unwrap_or(false);
        (
            runtime.running,
            active,
            runtime.host.clone(),
            runtime.port as i64,
        )
    };

    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    let settings = storage::gateway_settings::get(&conn)?;
    let active_provider = settings
        .active_provider_id
        .as_ref()
        .and_then(|pid| storage::providers::get_by_id(&conn, pid).ok())
        .map(
            |p| serde_json::json!({ "id": p.id, "name": p.name, "default_model": p.default_model }),
        );

    let gw_state = if !running {
        "stopped"
    } else if active {
        "active"
    } else {
        "running"
    };

    let last_error = if running {
        last_gateway_error(&conn)
    } else {
        None
    };

    let stats = storage::request_logs::get_stats(&conn).ok();
    let today_stats = stats
        .as_ref()
        .map(|s| {
            serde_json::json!({
                "requests": s.today_total,
                "errors": s.today_errors,
                "input_tokens": s.today_input_tokens,
                "output_tokens": s.today_output_tokens,
                "cache_read_tokens": s.today_cache_read_tokens,
                "cache_write_tokens": s.today_cache_write_tokens,
                "cost": s.today_cost,
            })
        })
        .unwrap_or_else(|| {
            serde_json::json!({
                "requests": 0,
                "errors": 0,
                "input_tokens": 0,
                "output_tokens": 0,
                "cache_read_tokens": 0,
                "cache_write_tokens": 0,
                "cost": 0.0,
            })
        });

    let latest_model = conn
        .query_row(
            "SELECT model FROM request_logs
             WHERE source = 'gateway' AND model IS NOT NULL AND model != ''
             ORDER BY timestamp DESC LIMIT 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok();

    Ok(serde_json::json!({
        "state": gw_state,
        "running": running,
        "host": if running { runtime_host } else { settings.host },
        "port": if running { runtime_port } else { settings.port },
        "active_provider": active_provider,
        "latest_model": latest_model,
        "last_error": last_error,
        "today": today_stats,
        // 花费拟人化:前端拿用户配置的花费预警阈值判断"吃撑",未配置用前端默认值。
        "cost_alert": {
            "enabled": settings.cost_alert_enabled,
            "threshold": settings.cost_alert_threshold,
        },
    }))
}

// ── Pet Chat Commands ─────────────────────────────────────────

#[tauri::command]
#[specta::specta]
pub fn get_pet_memory(state: State<'_, AppState>) -> Result<String, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    Ok(storage::app_settings::get(&conn, "pet_memory")?.unwrap_or_else(|| "{}".to_string()))
}

/// 原生右键菜单(替代 HTML 实现)——HTML 菜单画在宠物窗口里,菜单展开
/// 期间窗口区域全部接事件,挡底层应用。换成 OS 弹出菜单完全脱离 webview,
/// 不挡也不需要 resize 窗口。
///
/// 9 个角色用子菜单 + checked 标记当前选中。鼠标穿透用 CheckMenuItem。
/// 菜单事件统一在 lib.rs 的 on_menu_event 里处理(pet_ 前缀)。
#[tauri::command]
#[specta::specta]
pub fn show_pet_context_menu(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    use tauri::menu::{
        CheckMenuItemBuilder, ContextMenu, MenuBuilder, MenuItemBuilder, SubmenuBuilder,
    };

    let pet_win = app_handle
        .get_webview_window("pet")
        .ok_or_else(|| AppError::internal("pet window not found"))?;

    let zh = crate::is_chinese_locale_pub();
    let click_through = *state
        .pet_click_through
        .lock()
        .map_err(|_| AppError::internal("ct lock"))?;

    let (current_pet_type, active_provider_name, today_total) = {
        let conn = state.db.get().map_err(|_| AppError::internal("db lock"))?;
        let current_pet_type = storage::pet_settings::get(&conn)
            .map(|s| s.pet_type)
            .unwrap_or_else(|_| "robot".into());
        let settings = storage::gateway_settings::get(&conn)?;
        let active_provider_name = settings
            .active_provider_id
            .as_ref()
            .and_then(|pid| storage::providers::get_by_id(&conn, pid).ok())
            .map(|p| p.name);
        let today_total = storage::request_logs::get_stats(&conn)
            .map(|s| s.today_total)
            .unwrap_or(0);
        (current_pet_type, active_provider_name, today_total)
    };
    let (gateway_running, gateway_port) = {
        let runtime = state
            .gateway_runtime
            .lock()
            .map_err(|_| AppError::internal("runtime lock"))?;
        (runtime.running, runtime.port)
    };

    let pet_types: &[(&str, &str, &str)] = &[
        ("robot", "网关机器人", "Gateway Bot"),
        ("pixel-cat", "像素猫", "Pixel Cat"),
        ("slime", "史莱姆", "Slime"),
        ("fox", "CEO", "CEO"),
        ("octopus", "章鱼", "Octopus"),
        ("ghost", "麻凡", "MaFan"),
        ("ox", "奎奎", "KuiKui"),
        ("soldier", "分总", "FenZong"),
        ("coder", "振振", "ZhenZhen"),
    ];

    let mut switch_builder =
        SubmenuBuilder::new(&app_handle, if zh { "切换角色" } else { "Switch Pet" });
    for (id, zh_n, en_n) in pet_types {
        let label = if zh { *zh_n } else { *en_n };
        let item = CheckMenuItemBuilder::with_id(format!("pet_switch:{id}"), label)
            .checked(current_pet_type == *id)
            .build(&app_handle)
            .map_err(|e| AppError::internal(format!("menu: {e}")))?;
        switch_builder = switch_builder.item(&item);
    }
    let switch_submenu = switch_builder
        .build()
        .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let click_through_item = CheckMenuItemBuilder::with_id(
        "pet_toggle_click_through",
        if zh { "鼠标穿透" } else { "Click-through" },
    )
    .checked(click_through)
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let cc_hook_item = CheckMenuItemBuilder::with_id(
        "pet_cc_hook",
        if zh {
            "接收 CC 提醒"
        } else {
            "Receive CC alerts"
        },
    )
    .checked(crate::tools::claude_code::cc_hook_enabled())
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let gateway_status_label = if gateway_running {
        if zh {
            format!("网关运行中 · :{gateway_port}")
        } else {
            format!("Gateway running · :{gateway_port}")
        }
    } else if zh {
        "网关已停止".to_string()
    } else {
        "Gateway stopped".to_string()
    };
    let gateway_status_item = MenuItemBuilder::with_id("pet_info_gateway", gateway_status_label)
        .enabled(false)
        .build(&app_handle)
        .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let provider_label = active_provider_name
        .map(|name| {
            if zh {
                format!("当前供应商：{name}")
            } else {
                format!("Active: {name}")
            }
        })
        .unwrap_or_else(|| {
            if zh {
                "未选择供应商".to_string()
            } else {
                "No active provider".to_string()
            }
        });
    let provider_item = MenuItemBuilder::with_id("pet_info_provider", provider_label)
        .enabled(false)
        .build(&app_handle)
        .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let today_item = MenuItemBuilder::with_id(
        "pet_info_today",
        if zh {
            format!("今日请求：{today_total}")
        } else {
            format!("Today: {today_total} requests")
        },
    )
    .enabled(false)
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let start_gateway_item = MenuItemBuilder::with_id(
        "pet_start_gateway",
        if zh { "启动网关" } else { "Start Gateway" },
    )
    .enabled(!gateway_running)
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let stop_gateway_item = MenuItemBuilder::with_id(
        "pet_stop_gateway",
        if zh { "停止网关" } else { "Stop Gateway" },
    )
    .enabled(gateway_running)
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let restart_gateway_item = MenuItemBuilder::with_id(
        "pet_restart_gateway",
        if zh {
            "重启网关"
        } else {
            "Restart Gateway"
        },
    )
    .enabled(gateway_running)
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let open_gateway_item = MenuItemBuilder::with_id(
        "pet_open_gateway",
        if zh {
            "打开网关页"
        } else {
            "Open Gateway"
        },
    )
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let open_logs_item =
        MenuItemBuilder::with_id("pet_open_logs", if zh { "打开日志" } else { "Open Logs" })
            .build(&app_handle)
            .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let open_settings_item = MenuItemBuilder::with_id(
        "pet_open_settings",
        if zh { "打开设置" } else { "Open Settings" },
    )
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let reset_memory_item = MenuItemBuilder::with_id(
        "pet_reset_memory",
        if zh { "清空记忆" } else { "Reset Memory" },
    )
    .build(&app_handle)
    .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let hide_pet_item =
        MenuItemBuilder::with_id("pet_hide", if zh { "隐藏宠物" } else { "Hide Pet" })
            .build(&app_handle)
            .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    let menu = MenuBuilder::new(&app_handle)
        .item(&gateway_status_item)
        .item(&provider_item)
        .item(&today_item)
        .separator()
        .item(&start_gateway_item)
        .item(&stop_gateway_item)
        .item(&restart_gateway_item)
        .separator()
        .item(&open_gateway_item)
        .item(&open_logs_item)
        .separator()
        .item(&switch_submenu)
        .separator()
        .item(&click_through_item)
        .item(&cc_hook_item)
        .item(&open_settings_item)
        .item(&reset_memory_item)
        .separator()
        .item(&hide_pet_item)
        .build()
        .map_err(|e| AppError::internal(format!("menu: {e}")))?;

    // popup 要的是 Window 不是 WebviewWindow——从 WebviewWindow 拿底层 window 句柄。
    menu.popup(pet_win.as_ref().window().clone())
        .map_err(|e| AppError::internal(format!("popup: {e}")))?;

    Ok(())
}

/// 宠物窗口的鼠标穿透状态。三个入口(右键菜单 / tray / Settings)都改这里,
/// emit `pet-click-through-changed` 让所有 webview 同步。
#[tauri::command]
#[specta::specta]
pub fn get_pet_click_through(state: State<'_, AppState>) -> Result<bool, AppError> {
    Ok(*state
        .pet_click_through
        .lock()
        .map_err(|_| AppError::internal("lock failed"))?)
}

#[tauri::command]
#[specta::specta]
pub fn set_pet_click_through(
    value: bool,
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    *state
        .pet_click_through
        .lock()
        .map_err(|_| AppError::internal("lock failed"))? = value;
    let _ = PetClickThroughChanged(value).emit(&app_handle);
    Ok(value)
}

/// 从宠物右键菜单触发:把主窗口拉起来 + 通知前端导航到「宠物」设置页。
/// 主窗口可能被最小化/隐藏,所以先 unminimize 再 show + set_focus。
#[tauri::command]
#[specta::specta]
pub fn pet_open_settings(app_handle: tauri::AppHandle) -> Result<bool, AppError> {
    if let Some(w) = app_handle.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    let _ = PetOpenSettings.emit(&app_handle);
    Ok(true)
}

#[tauri::command]
#[specta::specta]
pub fn save_pet_memory(
    memory: String,
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::app_settings::set(&conn, "pet_memory", &memory)?;
    }
    // 广播给两个窗口:宠物窗口更新内存记忆,聊天页刷新编辑区
    let _ = crate::app::events::PetMemoryChanged(memory).emit(&app_handle);
    Ok(true)
}

/// 聊天记录封顶条数——超出保留最近的,防止 app_settings 无限膨胀。
const PET_CHAT_HISTORY_CAP: usize = 50;

/// 校验 + 封顶聊天历史 JSON。非法 JSON / 非数组一律拒绝(返回 Err),
/// 不静默吞成空数组——上游写坏了要能暴露出来。
fn normalize_chat_history(raw: &str) -> Result<String, AppError> {
    let parsed: serde_json::Value = serde_json::from_str(raw)
        .map_err(|e| AppError::validation(format!("chat history is not valid JSON: {e}")))?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| AppError::validation("chat history must be a JSON array"))?;
    let capped: Vec<&serde_json::Value> = if arr.len() > PET_CHAT_HISTORY_CAP {
        arr[arr.len() - PET_CHAT_HISTORY_CAP..].iter().collect()
    } else {
        arr.iter().collect()
    };
    serde_json::to_string(&capped).map_err(|e| AppError::internal(e.to_string()))
}

#[tauri::command]
#[specta::specta]
pub fn get_pet_chat_history(state: State<'_, AppState>) -> Result<String, AppError> {
    let conn = state
        .db
        .get()
        .map_err(|_| AppError::internal("DB lock failed"))?;
    Ok(storage::app_settings::get(&conn, "pet_chat_history")?.unwrap_or_else(|| "[]".to_string()))
}

/// 保存聊天历史(封顶后)+ 全窗口广播 PetChatUpdated。
/// 宠物窗口 / 主窗口聊天页任一方发消息后调它,另一方 listen 到即时刷新。
#[tauri::command]
#[specta::specta]
pub fn save_pet_chat_history(
    history: String,
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<String, AppError> {
    let normalized = normalize_chat_history(&history)?;
    {
        let conn = state
            .db
            .get()
            .map_err(|_| AppError::internal("DB lock failed"))?;
        storage::app_settings::set(&conn, "pet_chat_history", &normalized)?;
    }
    let _ = crate::app::events::PetChatUpdated(normalized.clone()).emit(&app_handle);
    Ok(normalized)
}

/// 用户自己发的消息。
#[tauri::command]
#[specta::specta]
pub async fn pet_chat(
    messages: Vec<serde_json::Value>,
    state: State<'_, AppState>,
) -> Result<String, AppError> {
    let url = gateway_chat_url(&state)?;
    crate::app::pet_gate::shared()
        .user(send_pet_chat(url, messages))
        .await
}

/// 宠物自己发起的调用(问候、播报、错误解读、搭话、记忆提取)。能不能发由后端判定。
#[tauri::command]
#[specta::specta]
pub async fn pet_proactive_chat(
    messages: Vec<serde_json::Value>,
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<String, AppError> {
    let url = gateway_chat_url(&state)?;
    crate::app::pet_gate::shared()
        .proactive(
            || pet_presence(&app_handle, &state.db),
            send_pet_chat(url, messages),
        )
        .await
}

/// 宠物现在能不能主动调用模型;不能的话是什么原因、还要等多久。
#[tauri::command]
#[specta::specta]
pub fn get_pet_proactive_status(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<PetProactiveStatus, AppError> {
    let presence = pet_presence(&app_handle, &state.db)?;
    Ok(crate::app::pet_gate::shared().status(presence, std::time::Instant::now()))
}

pub(crate) fn gateway_chat_url(state: &AppState) -> Result<String, AppError> {
    let runtime = state
        .gateway_runtime
        .lock()
        .map_err(|_| AppError::internal("Runtime lock failed"))?;
    if !runtime.running {
        return Err(AppError::new(
            crate::errors::codes::GATEWAY_NOT_RUNNING,
            "Gateway is not running",
        )
        .with_suggestion("Start the gateway from the pet menu or Gateway page"));
    }
    Ok(format!(
        "http://{}:{}/v1/chat/completions",
        format_host_for_url(&gateway_client_host(&runtime.host)),
        runtime.port
    ))
}

async fn send_pet_chat(url: String, messages: Vec<serde_json::Value>) -> Result<String, AppError> {
    let token = crate::security::local_token::ensure_token()?;
    let client = local_http_client(std::time::Duration::from_secs(120))?;

    let body = pet_chat_body(messages);

    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", "AgentGate-Pet/1.0")
        .json(&body)
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(pet_gateway_error(status.as_u16(), &text));
    }

    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::internal(format!("Parse error: {e}")))?;

    Ok(extract_chat_content(&json))
}

fn extract_chat_content(json: &serde_json::Value) -> String {
    // 空内容必须兜底为非空:推理模型可能把 max_tokens 全烧在 reasoning_content
    // 上返回空 content,空 assistant 消息进聊天历史会被 Kimi 等供应商 400 拒掉。
    let content = json["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .trim();
    if content.is_empty() {
        "...".to_string()
    } else {
        content.to_string()
    }
}

fn pet_chat_body(messages: Vec<serde_json::Value>) -> serde_json::Value {
    // 不带 temperature:部分模型只接受固定值(如 kimi-for-coding 仅允许 1),
    // 交给供应商默认值最稳。
    serde_json::json!({
        "model": "muxlayer",
        "messages": messages,
        "max_tokens": 200,
    })
}

pub(crate) fn local_http_client(timeout: std::time::Duration) -> Result<reqwest::Client, AppError> {
    // 回环请求绝不走系统/环境代理:本机代理(如 Clash)通常连不回宿主端口,
    // 会返回空 502,表现为宠物聊天"Gateway chat failed with HTTP 502"。
    reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()
        .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))
}

fn gateway_client_host(host: &str) -> String {
    match host.trim() {
        "" | "0.0.0.0" | "::" => "127.0.0.1".to_string(),
        other => other.to_string(),
    }
}

fn format_host_for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') && !host.ends_with(']') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

fn pet_gateway_error(status: u16, body: &str) -> AppError {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    let err = parsed.as_ref().and_then(|v| v.get("error"));
    let code = err
        .and_then(|e| e.get("code"))
        .and_then(|v| v.as_str())
        .unwrap_or("PET_GATEWAY_CHAT_ERROR");
    let message = err
        .and_then(|e| e.get("message"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Gateway chat failed with HTTP {status}"));
    let detail = err
        .and_then(|e| e.get("detail"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.chars().take(1000).collect())
            }
        });
    let suggestion = err
        .and_then(|e| e.get("suggestion"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty());

    let mut app_error = AppError::new(code, message);
    if let Some(detail) = detail {
        app_error = app_error.with_detail(detail);
    }
    if let Some(suggestion) = suggestion {
        app_error = app_error.with_suggestion(suggestion);
    }
    app_error
}

#[cfg(test)]
mod pet_chat_tests {
    use super::*;

    #[test]
    fn extract_chat_content_never_returns_empty() {
        // 推理模型可能把 max_tokens 烧完在 reasoning_content 上,content 为空串;
        // 空串进聊天历史,下一轮会被 Kimi 等供应商 400 拒掉
        // ("message with role 'assistant' must not be empty")。
        let reasoning_only = serde_json::json!({
            "choices": [{"message": {"content": "", "reasoning_content": "thinking..."}}]
        });
        assert!(!extract_chat_content(&reasoning_only).trim().is_empty());

        let whitespace = serde_json::json!({
            "choices": [{"message": {"content": "  \n"}}]
        });
        assert!(!extract_chat_content(&whitespace).trim().is_empty());

        let missing = serde_json::json!({"choices": []});
        assert_eq!(extract_chat_content(&missing), "...");

        let normal = serde_json::json!({
            "choices": [{"message": {"content": "你好!"}}]
        });
        assert_eq!(extract_chat_content(&normal), "你好!");
    }

    #[test]
    fn normalize_chat_history_rejects_bad_json() {
        assert!(normalize_chat_history("not json").is_err());
        assert!(normalize_chat_history("{\"a\":1}").is_err()); // 对象不是数组
    }

    #[test]
    fn normalize_chat_history_keeps_valid_array() {
        let raw = r#"[{"role":"user","content":"hi"},{"role":"assistant","content":"yo"}]"#;
        let out = normalize_chat_history(raw).unwrap();
        let arr: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["content"], "hi");
    }

    #[test]
    fn normalize_chat_history_caps_to_last_n() {
        let msgs: Vec<serde_json::Value> = (0..80)
            .map(|i| serde_json::json!({"role":"user","content":i}))
            .collect();
        let raw = serde_json::to_string(&msgs).unwrap();
        let out = normalize_chat_history(&raw).unwrap();
        let arr: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
        assert_eq!(arr.len(), PET_CHAT_HISTORY_CAP);
        // 保留的是最近的:第一条应是 index 30(80 - 50)
        assert_eq!(arr[0]["content"], 30);
        assert_eq!(arr[PET_CHAT_HISTORY_CAP - 1]["content"], 79);
    }

    #[test]
    fn pet_chat_body_omits_temperature() {
        // kimi-for-coding 只接受 temperature=1,带 0.8 会被 400 拒掉;
        // 请求体不带 temperature,交给供应商默认值。
        let body = pet_chat_body(vec![serde_json::json!({"role":"user","content":"hi"})]);
        assert_eq!(body["model"], "muxlayer");
        assert_eq!(body["max_tokens"], 200);
        assert_eq!(body["messages"][0]["content"], "hi");
        assert!(
            body.get("temperature").is_none(),
            "不应携带 temperature: {body}"
        );
    }

    /// 指向一个必然拒绝连接的地址,模拟"代理劫持回环请求"。
    const BROKEN_PROXY: &str = "http://127.0.0.1:1";

    #[tokio::test]
    async fn local_http_client_ignores_proxy_env() {
        // 系统代理(如 Clash)通常连不回宿主回环端口,会吐空 502;
        // 宠物 → 网关的回环请求必须绕过代理。
        // 代理变量对整个进程生效,在本进程里设会让同时在跑的其他测试连错地址,
        // 所以带着变量重新运行自己,在子进程里验证。
        if std::env::var("HTTP_PROXY").as_deref() != Ok(BROKEN_PROXY) {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    concat!(module_path!(), "::local_http_client_ignores_proxy_env")
                        .split_once("::")
                        .unwrap()
                        .1,
                ])
                .env("http_proxy", BROKEN_PROXY)
                .env("HTTP_PROXY", BROKEN_PROXY)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{stdout}");
            assert!(stdout.contains("1 passed"), "子进程没有跑到测试: {stdout}");
            return;
        }

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
            }
        });
        let client = local_http_client(std::time::Duration::from_secs(5)).unwrap();
        let resp = client
            .get(format!("http://{addr}/"))
            .send()
            .await
            .expect("回环请求不应被代理劫持");
        assert_eq!(resp.status(), 200);
    }

    #[test]
    fn gateway_client_host_uses_loopback_for_wildcard_bind() {
        assert_eq!(gateway_client_host("0.0.0.0"), "127.0.0.1");
        assert_eq!(gateway_client_host("::"), "127.0.0.1");
        assert_eq!(gateway_client_host("127.0.0.1"), "127.0.0.1");
    }

    #[test]
    fn format_host_for_url_wraps_ipv6() {
        assert_eq!(format_host_for_url("127.0.0.1"), "127.0.0.1");
        assert_eq!(format_host_for_url("::1"), "[::1]");
        assert_eq!(format_host_for_url("[::1]"), "[::1]");
    }

    #[test]
    fn pet_gateway_error_extracts_openai_error_shape() {
        let err = pet_gateway_error(
            503,
            r#"{"error":{"message":"No active provider configured","code":"ACTIVE_PROVIDER_NOT_FOUND","detail":"none","suggestion":"pick one"}}"#,
        );
        assert_eq!(err.code, "ACTIVE_PROVIDER_NOT_FOUND");
        assert_eq!(err.message, "No active provider configured");
        assert_eq!(err.detail, Some("none".to_string()));
        assert_eq!(err.suggestion, Some("pick one".to_string()));
    }

    #[test]
    fn pet_gateway_error_keeps_plain_body_as_detail() {
        let err = pet_gateway_error(500, "plain failure");
        assert_eq!(err.code, "PET_GATEWAY_CHAT_ERROR");
        assert_eq!(err.message, "Gateway chat failed with HTTP 500");
        assert_eq!(err.detail, Some("plain failure".to_string()));
    }

    /// 宠物自己的失败如果算作「网关报错」,前端会为它再调一次模型,循环放大。
    #[test]
    fn the_pets_own_failures_are_not_reported_back_to_it() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        let log = |id: &str, at: &str, client: Option<&str>| {
            conn.execute(
                "INSERT INTO request_logs (id, request_id, timestamp, client, error_message)
                 VALUES (?1, ?1, ?2, ?3, ?1)",
                rusqlite::params![id, at, client],
            )
            .unwrap();
        };
        log("pet failed", "2026-01-01T00:00:09Z", Some("Pet"));
        assert_eq!(last_gateway_error(&conn), None);
        log("unknown client failed", "2026-01-01T00:00:01Z", None);
        assert_eq!(
            last_gateway_error(&conn).unwrap()["message"],
            "unknown client failed"
        );
        log("codex failed", "2026-01-01T00:00:02Z", Some("Codex"));
        assert_eq!(
            last_gateway_error(&conn).unwrap()["message"],
            "codex failed"
        );
    }
}
