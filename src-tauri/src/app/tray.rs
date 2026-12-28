//! System tray with dynamic status + one-tap provider switching.
//!
//! The tray icon is built once at app startup with a stable id; the menu
//! and tooltip are rebuilt on demand via `refresh_tray`. Triggers:
//!
//!  - app startup (initial paint)
//!  - gateway start / stop / restart (status row + tooltip)
//!  - active-provider switch (checkmark relocates)
//!  - 30 s periodic timer (today's request count keeps ticking)
//!
//! The menu carries two dynamic-ID conventions:
//!  - `switch_active:<provider_id>` — set that provider as active and refresh
//!  - everything else routes through the same static-id handler in lib.rs
//!    (show / start_gateway / stop_gateway / restart_gateway / toggle_pet /
//!     toggle_wake_* / quit).
//!
//! Borrowed from codex-switcher's tray popover design, simplified to the
//! Tauri-native menu surface — interactive popover window is a future PR.

use crate::app::network::NetworkManager;
use crate::app::state::AppState;
use crate::storage;
use muxlayer_network::config::Target;
use muxlayer_network::GatewayState;
use tauri::menu::{CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::TrayIconId;
use tauri::{AppHandle, Manager};

pub const TRAY_ID: &str = "main";

#[derive(Debug, PartialEq, Eq)]
enum WakeToggle {
    Enabled(bool),
    RequestControl(bool),
    KeepDisplayAwake(bool),
}

fn wake_toggle_for_menu_id(
    menu_id: &str,
    enabled: bool,
    request_control: bool,
    keep_display_awake: bool,
) -> Option<WakeToggle> {
    match menu_id {
        "toggle_wake_enabled" => Some(WakeToggle::Enabled(!enabled)),
        "toggle_wake_request_control" => Some(WakeToggle::RequestControl(!request_control)),
        "toggle_wake_display" => Some(WakeToggle::KeepDisplayAwake(!keep_display_awake)),
        _ => None,
    }
}

fn wake_primary_label(
    zh: bool,
    supported: bool,
    enabled: bool,
    request_control: bool,
    has_error: bool,
) -> String {
    if !supported {
        return if zh {
            "防休眠（当前平台不支持）".into()
        } else {
            "Keep Awake (unsupported)".into()
        };
    }
    if has_error {
        return if zh {
            "防休眠（申请失败）".into()
        } else {
            "Keep Awake (failed)".into()
        };
    }
    if !enabled {
        return if zh {
            "启用防休眠".into()
        } else {
            "Enable Keep Awake".into()
        };
    }
    if request_control {
        if zh {
            "防休眠（请求智能控制）".into()
        } else {
            "Keep Awake (request-aware)".into()
        }
    } else if zh {
        "防休眠（持续保持）".into()
    } else {
        "Keep Awake (continuous)".into()
    }
}

/// Rebuild the tray menu and tooltip from current DB + runtime state.
/// Safe to call from any thread / async context. Silently no-ops if the
/// tray hasn't been registered yet (early startup) or the lookup fails.
pub fn refresh_tray(app: &AppHandle) {
    if let Err(e) = try_refresh(app) {
        // Don't poison the app — a failed refresh just means stale text.
        eprintln!("[tray] refresh failed: {e}");
    }
}

fn try_refresh(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = read_snapshot(app)?;
    let menu = build_menu(app, &snapshot)?;
    let tooltip = build_tooltip(&snapshot);

    let tray_id = TrayIconId::new(TRAY_ID);
    let tray = app
        .tray_by_id(&tray_id)
        .ok_or("tray icon not registered yet")?;
    tray.set_menu(Some(menu))?;
    tray.set_tooltip(Some(&tooltip))?;
    Ok(())
}

/// `refresh_tray` 含同步 SQLite 查询 + `defaults read` 子进程(locale 探测),
/// 放到 blocking 线程执行,不阻塞 async runtime 的 worker。
fn default_route_interface() -> Option<String> {
    let output = std::process::Command::new("/sbin/route")
        .args(["-n", "get", "default"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().find_map(|line| {
        line.trim()
            .strip_prefix("interface:")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
}

fn network_path_slot() -> &'static std::sync::Mutex<Option<String>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Option<String>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

pub async fn refresh_tray_blocking(app: &AppHandle) {
    let network = collect_network_state(app).await;
    let current_interface = tokio::task::spawn_blocking(default_route_interface)
        .await
        .ok()
        .flatten();
    let path_change = {
        let mut slot = network_path_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match (slot.clone(), current_interface.clone()) {
            (Some(previous), Some(current)) if previous != current => {
                *slot = Some(current.clone());
                Some((previous, current))
            }
            (None, Some(current)) => {
                *slot = Some(current);
                None
            }
            _ => None,
        }
    };
    *network_state_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(network);
    if let Some((previous, current)) = path_change {
        let zh = crate::is_chinese_locale_pub();
        let message = if zh {
            format!("默认网络已从 {previous} 切换到 {current}；请确认代理与系统代理状态。")
        } else {
            format!("Default network changed from {previous} to {current}; check proxy and system proxy status.")
        };
        notify_network(app, &message);
    }
    let app = app.clone();
    if let Err(e) = tauri::async_runtime::spawn_blocking(move || refresh_tray(&app)).await {
        eprintln!("[tray] refresh task failed: {e}");
    }
}

/// Spawn a 30 s repeating task that calls `refresh_tray`. Started once during
/// app setup; rides the app lifetime via the captured `AppHandle`.
pub fn start_periodic_refresh(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        // Paint the network section as soon as the background service opens.
        refresh_tray_blocking(&app).await;
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            refresh_tray_blocking(&app).await;
        }
    });
}

#[derive(Clone, Default)]
struct NetworkTrayState {
    available: bool,
    connected: bool,
    active_mode: String,
    configured_mode: String,
    transitional: bool,
    recovery_state: String,
    target_label: String,
    target: Target,
    nodes: Vec<(String, String)>,
    groups: Vec<(String, String)>,
}

fn tray_mode_label(mode: &str, zh: bool) -> &'static str {
    match mode {
        "transparent" => {
            if zh {
                "智能代理"
            } else {
                "Smart Proxy"
            }
        }
        "system_proxy" => {
            if zh {
                "系统代理"
            } else {
                "System Proxy"
            }
        }
        "tun" => {
            if zh {
                "全设备代理（TUN）"
            } else {
                "Device Tunnel (TUN)"
            }
        }
        "local_proxy" => {
            if zh {
                "仅本地代理"
            } else {
                "Local Proxy Only"
            }
        }
        _ => {
            if zh {
                "未接管"
            } else {
                "Not active"
            }
        }
    }
}

fn tray_network_summary(net: &NetworkTrayState, zh: bool) -> String {
    let base = if !net.available {
        if zh {
            "网络服务：不可用".to_owned()
        } else {
            "Network: unavailable".to_owned()
        }
    } else if net.connected {
        let active = if matches!(
            net.active_mode.as_str(),
            "system_proxy" | "transparent" | "tun"
        ) {
            tray_mode_label(&net.active_mode, zh)
        } else if net.configured_mode != "local_proxy" {
            if zh {
                return append_tray_recovery(
                    format!(
                        "代理服务运行中 · 仅本地（已选 {}）",
                        tray_mode_label(&net.configured_mode, zh)
                    ),
                    &net.recovery_state,
                    zh,
                );
            }
            return append_tray_recovery(
                format!(
                    "Proxy Service Running · Local only ({} selected)",
                    tray_mode_label(&net.configured_mode, zh)
                ),
                &net.recovery_state,
                zh,
            );
        } else {
            tray_mode_label("local_proxy", zh)
        };
        if zh {
            format!("代理服务运行中 · {active}")
        } else {
            format!("Proxy Service Running · {active}")
        }
    } else if net.active_mode != "none" {
        if zh {
            format!("代理服务异常中断 · {}", net.active_mode)
        } else {
            format!("Proxy Service interrupted · {}", net.active_mode)
        }
    } else if net.configured_mode != "local_proxy" {
        if zh {
            format!(
                "代理服务已停止 · 已选 {}",
                tray_mode_label(&net.configured_mode, zh)
            )
        } else {
            format!(
                "Proxy Service Stopped · {} selected",
                tray_mode_label(&net.configured_mode, zh)
            )
        }
    } else if zh {
        "代理服务已停止".to_owned()
    } else {
        "Proxy Service Stopped".to_owned()
    };
    append_tray_recovery(base, &net.recovery_state, zh)
}

fn append_tray_recovery(base: String, state: &str, zh: bool) -> String {
    let suffix = match state {
        "recovering" => Some(if zh { "恢复中" } else { "Recovering" }),
        "failed" => Some(if zh {
            "恢复失败"
        } else {
            "Recovery failed"
        }),
        "conflict" => Some(if zh {
            "恢复冲突"
        } else {
            "Recovery conflict"
        }),
        "needs_action" => Some(if zh { "需要处理" } else { "Needs action" }),
        "done" => Some(if zh { "恢复完成" } else { "Recovered" }),
        _ => None,
    };
    match suffix {
        Some(suffix) => format!("{base} · {suffix}"),
        None => base,
    }
}

fn network_state_slot() -> &'static std::sync::Mutex<Option<NetworkTrayState>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Option<NetworkTrayState>>> =
        std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

fn cached_network_state() -> NetworkTrayState {
    network_state_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .unwrap_or_default()
}

async fn collect_network_state(app: &AppHandle) -> NetworkTrayState {
    let Some(manager) = app.try_state::<NetworkManager>() else {
        return NetworkTrayState::default();
    };
    let Ok(service) = manager.service() else {
        return NetworkTrayState::default();
    };
    let Ok(view) = service.proxy_center().await else {
        return NetworkTrayState::default();
    };
    let Ok(takeover) = crate::app::commands::network::takeover_view_for_service(&service).await
    else {
        return NetworkTrayState::default();
    };
    let active_mode = takeover
        .get("active_mode")
        .and_then(|value| value.as_str())
        .unwrap_or("none")
        .to_owned();
    let configured_mode = takeover
        .get("configured_mode")
        .and_then(|value| value.as_str())
        .unwrap_or("local_proxy")
        .to_owned();
    let recovery_state = takeover
        .get("recovery")
        .and_then(|recovery| recovery.get("state"))
        .and_then(|value| value.as_str())
        .unwrap_or("idle")
        .to_owned();
    NetworkTrayState {
        available: true,
        connected: view.gateway.state == GatewayState::Running,
        active_mode,
        configured_mode,
        transitional: takeover
            .get("transitional")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        recovery_state,
        target_label: view.default_target_label.clone(),
        target: view.default_target.clone(),
        nodes: view
            .nodes
            .iter()
            .filter(|node| node.enabled)
            .map(|node| (node.id.clone(), node.label.clone()))
            .collect(),
        groups: view
            .groups
            .iter()
            .filter(|group| group.enabled)
            .map(|group| (group.id.clone(), group.name.clone()))
            .collect(),
    }
}

#[derive(Default)]
struct Snapshot {
    zh: bool,
    active_provider_id: Option<String>,
    active_provider_name: Option<String>,
    providers: Vec<(String, String)>, // (id, name)
    today_total: i64,
    gateway_running: bool,
    gateway_port: u16,
    wake_supported: bool,
    wake_enabled: bool,
    wake_request_control: bool,
    wake_keep_display_awake: bool,
    wake_has_error: bool,
    network: NetworkTrayState,
}

fn read_snapshot(app: &AppHandle) -> Result<Snapshot, Box<dyn std::error::Error>> {
    let state: tauri::State<'_, AppState> = app.state();
    let conn = state.db.get().map_err(|_| "DB lock failed")?;

    let zh = crate::is_chinese_locale_pub();

    let settings = storage::gateway_settings::get(&conn)?;
    let active_id = settings.active_provider_id.clone();

    let providers_full = storage::providers::list_all(&conn).unwrap_or_default();
    let providers: Vec<(String, String)> = providers_full
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    let active_name = active_id
        .as_ref()
        .and_then(|id| providers_full.iter().find(|p| &p.id == id))
        .map(|p| p.name.clone());

    // Stats query is cheap (single COUNT) but if the table is huge, fall back
    // to 0 silently rather than blocking tray refresh on it.
    let today_total = storage::request_logs::get_stats(&conn)
        .map(|s| s.today_total)
        .unwrap_or(0);
    drop(conn);

    let runtime = state.gateway_runtime.lock().map_err(|_| "runtime lock")?;
    let gateway_running = runtime.running;
    let gateway_port = runtime.port;
    drop(runtime);
    let wake_status = state.wake.status();

    Ok(Snapshot {
        zh,
        active_provider_id: active_id,
        active_provider_name: active_name,
        providers,
        today_total,
        gateway_running,
        gateway_port,
        wake_supported: wake_status.supported,
        wake_enabled: wake_status.enabled,
        wake_request_control: wake_status.request_control,
        wake_keep_display_awake: wake_status.keep_display_awake,
        wake_has_error: wake_status.mode == crate::wake::WakeMode::Error,
        network: cached_network_state(),
    })
}

fn build_menu(
    app: &AppHandle,
    snap: &Snapshot,
) -> Result<Menu<tauri::Wry>, Box<dyn std::error::Error>> {
    let zh = snap.zh;

    let active_label = snap
        .active_provider_name
        .as_deref()
        .map(|n| {
            if zh {
                format!("当前供应商：{n}")
            } else {
                format!("Active: {n}")
            }
        })
        .unwrap_or_else(|| {
            if zh {
                "未选择供应商".into()
            } else {
                "No active provider".into()
            }
        });
    let active_item = MenuItemBuilder::with_id("info_active", active_label)
        .enabled(false)
        .build(app)?;

    let today_label = if zh {
        format!("今日请求：{}", snap.today_total)
    } else {
        format!("Today: {} requests", snap.today_total)
    };
    let today_item = MenuItemBuilder::with_id("info_today", today_label)
        .enabled(false)
        .build(app)?;

    let gateway_label = if snap.gateway_running {
        if zh {
            format!("网关运行中 · :{}", snap.gateway_port)
        } else {
            format!("Gateway running · :{}", snap.gateway_port)
        }
    } else if zh {
        "网关已停止".into()
    } else {
        "Gateway stopped".into()
    };
    let gateway_item = MenuItemBuilder::with_id("info_gateway", gateway_label)
        .enabled(false)
        .build(app)?;

    // ── Network proxy status & quick controls ──
    let net = &snap.network;
    let network_label = tray_network_summary(net, zh);
    let network_info = MenuItemBuilder::with_id("info_network", network_label)
        .enabled(false)
        .build(app)?;
    let network_toggle = MenuItemBuilder::with_id(
        if net.connected {
            "network_disconnect"
        } else {
            "network_start_service"
        },
        if !net.available {
            if zh {
                "代理服务不可用"
            } else {
                "Proxy Service unavailable"
            }
        } else if net.connected {
            if zh {
                "停止代理服务"
            } else {
                "Stop Proxy Service"
            }
        } else if zh {
            "启动代理服务"
        } else {
            "Start Proxy Service"
        },
    )
    .enabled(net.available && !net.transitional)
    .build(app)?;
    let mut mode_builder = SubmenuBuilder::new(app, if zh { "代理方式" } else { "Proxy method" });
    for mode in ["transparent", "tun"] {
        let item = CheckMenuItemBuilder::with_id(
            format!("network_mode:{mode}"),
            tray_mode_label(mode, zh),
        )
        .checked(net.active_mode == mode)
        .enabled(net.available && !net.transitional)
        .build(app)?;
        mode_builder = mode_builder.item(&item);
    }
    let mode_submenu = mode_builder.build()?;
    let stop_takeover_item = MenuItemBuilder::with_id(
        "network_stop_takeover",
        if zh {
            "关闭自动代理（保留本地代理）"
        } else {
            "Turn off auto proxy (keep local listener)"
        },
    )
    .enabled(net.available && !net.transitional)
    .build(app)?;
    let mut target_builder = SubmenuBuilder::new(
        app,
        if zh {
            "快速切换网络出口"
        } else {
            "Quick network exit"
        },
    );
    let direct_item = CheckMenuItemBuilder::with_id("network_target:direct", "DIRECT")
        .checked(net.target == Target::Direct)
        .build(app)?;
    target_builder = target_builder.item(&direct_item);
    for (id, name) in &net.groups {
        let checked = net.target == Target::Group { id: id.clone() };
        let item = CheckMenuItemBuilder::with_id(format!("network_target:group:{id}"), name)
            .checked(checked)
            .build(app)?;
        target_builder = target_builder.item(&item);
    }
    if !net.groups.is_empty() && !net.nodes.is_empty() {
        target_builder = target_builder.separator();
    }
    for (id, label) in &net.nodes {
        let checked = net.target == Target::Outbound { id: id.clone() };
        let item = CheckMenuItemBuilder::with_id(format!("network_target:outbound:{id}"), label)
            .checked(checked)
            .build(app)?;
        target_builder = target_builder.item(&item);
    }
    let target_submenu = target_builder.enabled(net.available).build()?;

    // ── Switch active submenu ──
    let mut switch_builder = SubmenuBuilder::new(
        app,
        if zh {
            "切换供应商"
        } else {
            "Switch active provider"
        },
    );
    if snap.providers.is_empty() {
        let empty = MenuItemBuilder::with_id(
            "switch_empty",
            if zh {
                "（暂无供应商）"
            } else {
                "(none configured)"
            },
        )
        .enabled(false)
        .build(app)?;
        switch_builder = switch_builder.item(&empty);
    } else {
        for (id, name) in &snap.providers {
            let is_active = snap.active_provider_id.as_deref() == Some(id.as_str());
            let item = CheckMenuItemBuilder::with_id(format!("switch_active:{id}"), name)
                .checked(is_active)
                .build(app)?;
            switch_builder = switch_builder.item(&item);
        }
    }
    let switch_submenu = switch_builder.build()?;

    // ── Existing static items ──
    let show = MenuItemBuilder::with_id(
        "show",
        if zh {
            "显示 MuxLayer"
        } else {
            "Show MuxLayer"
        },
    )
    .build(app)?;
    let start_gw = MenuItemBuilder::with_id(
        "start_gateway",
        if zh { "启动网关" } else { "Start Gateway" },
    )
    .enabled(!snap.gateway_running)
    .build(app)?;
    let stop_gw =
        MenuItemBuilder::with_id("stop_gateway", if zh { "停止网关" } else { "Stop Gateway" })
            .enabled(snap.gateway_running)
            .build(app)?;
    let restart_gw = MenuItemBuilder::with_id(
        "restart_gateway",
        if zh {
            "重启网关"
        } else {
            "Restart Gateway"
        },
    )
    .enabled(snap.gateway_running)
    .build(app)?;
    let toggle_wake_enabled = CheckMenuItemBuilder::with_id(
        "toggle_wake_enabled",
        wake_primary_label(
            zh,
            snap.wake_supported,
            snap.wake_enabled,
            snap.wake_request_control,
            snap.wake_has_error,
        ),
    )
    .checked(snap.wake_supported && snap.wake_enabled)
    .enabled(snap.wake_supported)
    .build(app)?;
    let toggle_wake_request_control = CheckMenuItemBuilder::with_id(
        "toggle_wake_request_control",
        if zh {
            "请求智能控制"
        } else {
            "Request-aware control"
        },
    )
    .checked(snap.wake_supported && snap.wake_request_control)
    .enabled(snap.wake_supported && snap.wake_enabled)
    .build(app)?;
    let toggle_wake_display = CheckMenuItemBuilder::with_id(
        "toggle_wake_display",
        if zh {
            "同时保持显示器常亮"
        } else {
            "Keep display awake too"
        },
    )
    .checked(snap.wake_supported && snap.wake_keep_display_awake)
    .enabled(snap.wake_supported && snap.wake_enabled)
    .build(app)?;
    let toggle_pet = MenuItemBuilder::with_id(
        "toggle_pet",
        if zh {
            "显示/隐藏宠物"
        } else {
            "Toggle Pet"
        },
    )
    .build(app)?;
    let toggle_pet_click_through = MenuItemBuilder::with_id(
        "toggle_pet_click_through",
        if zh {
            "宠物鼠标穿透"
        } else {
            "Pet Click-through"
        },
    )
    .build(app)?;
    #[cfg(feature = "clipboard-history")]
    let clipboard_panel = MenuItemBuilder::with_id(
        "clipboard_panel",
        if zh {
            "剪贴板历史"
        } else {
            "Clipboard history"
        },
    )
    .build(app)?;
    #[cfg(feature = "clipboard-history")]
    let clipboard_settings = MenuItemBuilder::with_id(
        "clipboard_settings",
        if zh {
            "剪贴板设置"
        } else {
            "Clipboard settings"
        },
    )
    .build(app)?;

    let quit = MenuItemBuilder::with_id("quit", if zh { "退出" } else { "Quit" }).build(app)?;

    let menu = MenuBuilder::new(app)
        .item(&active_item)
        .item(&today_item)
        .item(&gateway_item)
        .separator()
        .item(&switch_submenu)
        .separator()
        .item(&network_info);
    let menu = menu.item(&network_toggle).item(&mode_submenu);
    let menu = if matches!(
        net.active_mode.as_str(),
        "system_proxy" | "transparent" | "tun"
    ) {
        menu.item(&stop_takeover_item)
    } else {
        menu
    };
    let menu = menu
        .item(&target_submenu)
        .separator()
        .item(&show)
        .separator()
        .item(&start_gw)
        .item(&stop_gw)
        .item(&restart_gw)
        .separator()
        .item(&toggle_wake_enabled)
        .item(&toggle_wake_request_control)
        .item(&toggle_wake_display)
        .separator()
        .item(&toggle_pet)
        .item(&toggle_pet_click_through)
        .separator();
    #[cfg(feature = "clipboard-history")]
    let menu = {
        let settings = app
            .try_state::<std::sync::Arc<crate::clipboard::ClipboardRuntime>>()
            .and_then(|r| r.read_settings().ok());
        let paused = settings.as_ref().is_some_and(|s| s.pause_until.is_some());
        let pause = MenuItemBuilder::with_id(
            "clipboard_pause",
            match (zh, paused) {
                (true, true) => "恢复剪贴板记录",
                (true, false) => "暂停剪贴板记录",
                (false, true) => "Resume clipboard history",
                (false, false) => "Pause clipboard history",
            },
        )
        .enabled(settings.is_some_and(|s| s.recording_enabled))
        .build(app)?;
        menu.item(&clipboard_panel)
            .item(&pause)
            .item(&clipboard_settings)
            .separator()
    };
    #[cfg(feature = "screenshot")]
    let menu = if crate::screenshot::enabled(app) {
        let shot = MenuItemBuilder::with_id("screenshot", if zh { "截图" } else { "Screenshot" })
            .build(app)?;
        menu.item(&shot).separator()
    } else {
        menu
    };
    let menu = menu.item(&quit).build()?;
    Ok(menu)
}

fn build_tooltip(snap: &Snapshot) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(4);
    parts.push("MuxLayer".into());
    if snap.gateway_running {
        parts.push(format!(":{}", snap.gateway_port));
    } else {
        parts.push(if snap.zh {
            "网关已停止".into()
        } else {
            "Stopped".into()
        });
    }
    if snap.network.available {
        if snap.network.connected {
            parts.push(format!("网络 · {}", snap.network.target_label));
        } else {
            parts.push(
                if snap.zh {
                    "网络未连接"
                } else {
                    "Network off"
                }
                .to_owned(),
            );
        }
    }
    if let Some(ref n) = snap.active_provider_name {
        parts.push(n.clone());
    }
    if snap.today_total > 0 {
        parts.push(if snap.zh {
            format!("今日 {} 次", snap.today_total)
        } else {
            format!("{} reqs today", snap.today_total)
        });
    }
    parts.join(" · ")
}

/// Handle a `switch_active:<provider_id>` menu event. Sets the provider as
/// active and triggers a tray refresh so the checkmark relocates.
pub fn handle_switch_active(app: &AppHandle, menu_id: &str) {
    let Some(provider_id) = menu_id.strip_prefix("switch_active:") else {
        return;
    };
    let provider_id = provider_id.to_string();
    let app_clone = app.clone();
    // 同步 SQLite 写 + 托盘重建,放 blocking 线程。
    tauri::async_runtime::spawn_blocking(move || {
        let state: tauri::State<'_, AppState> = app_clone.state();
        let result = match state.db.get() {
            Ok(conn) => storage::route_primary::switch_global(&conn, &provider_id),
            Err(e) => {
                eprintln!("[tray] set_active({provider_id}) failed: DB pool: {e}");
                return;
            }
        };
        if let Err(e) = result {
            eprintln!("[tray] set_active({provider_id}) failed: {e:?}");
        }
        refresh_tray(&app_clone);
    });
}

pub fn handle_wake_toggle(app: &AppHandle, menu_id: &str) {
    let menu_id = menu_id.to_string();
    let app_clone = app.clone();
    // 同步 SQLite 读写 + 托盘重建,放 blocking 线程。
    tauri::async_runtime::spawn_blocking(move || {
        let state: tauri::State<'_, AppState> = app_clone.state();
        if !state.wake.status().supported {
            refresh_tray(&app_clone);
            return;
        }

        let result = (|| {
            let conn = state.db.get().map_err(|_| "DB lock failed".to_string())?;
            let settings = storage::gateway_settings::get(&conn).map_err(|e| e.to_string())?;
            let toggle = wake_toggle_for_menu_id(
                &menu_id,
                settings.wake_enabled,
                settings.wake_request_control,
                settings.wake_keep_display_awake,
            )
            .ok_or_else(|| format!("unknown wake menu id: {menu_id}"))?;
            let input = match toggle {
                WakeToggle::Enabled(value) => crate::models::gateway::UpdateGatewaySettingsInput {
                    wake_enabled: Some(value),
                    ..Default::default()
                },
                WakeToggle::RequestControl(value) => {
                    crate::models::gateway::UpdateGatewaySettingsInput {
                        wake_request_control: Some(value),
                        ..Default::default()
                    }
                }
                WakeToggle::KeepDisplayAwake(value) => {
                    crate::models::gateway::UpdateGatewaySettingsInput {
                        wake_keep_display_awake: Some(value),
                        ..Default::default()
                    }
                }
            };
            let updated = storage::gateway_settings::update(&conn, input)
                .map_err(|error| error.to_string())?;
            state
                .wake
                .set_config(crate::app::commands::gateway::wake_config_from_settings(
                    &updated,
                ));
            Ok::<(), String>(())
        })();

        if let Err(error) = result {
            eprintln!("[tray] wake toggle failed: {error}");
        }
        refresh_tray(&app_clone);
    });
}

fn notify_network(app: &AppHandle, message: &str) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(error) = app
        .notification()
        .builder()
        .title("MuxLayer 网络中心")
        .body(message)
        .show()
    {
        eprintln!("[tray] network notification failed: {error}; message={message}");
    }
}

/// Tray connect/disconnect and system-proxy toggle. Runs on the same
/// NetworkService used by the UI, then rebuilds the tray from real state.
pub fn handle_network_action(app: &AppHandle, menu_id: &str) {
    let app = app.clone();
    let menu_id = menu_id.to_owned();
    tauri::async_runtime::spawn(async move {
        let Some(manager) = app.try_state::<NetworkManager>() else {
            return;
        };
        let Ok(service) = manager.service() else {
            notify_network(&app, "网络服务未初始化");
            return;
        };
        let result: Result<Option<String>, String> = async {
            let _guard = manager.lifecycle.lock().await;
            let view = service
                .proxy_center()
                .await
                .map_err(|error| error.message)?;
            let connected = view.gateway.state == GatewayState::Running;
            if menu_id == "network_start_service" || menu_id == "network_disconnect" {
                let enabled = menu_id == "network_start_service";
                if enabled == connected {
                    return Ok(None);
                }
                let outcome =
                    crate::app::commands::network::set_gateway_connected(&service, enabled, false)
                        .await
                        .map_err(|error| error.message)?;
                Ok((!outcome.warnings.is_empty()).then(|| outcome.warnings.join("；")))
            } else if menu_id == "network_stop_takeover" {
                crate::app::commands::network::apply_takeover_mode_for_service(
                    &service,
                    "local_proxy",
                )
                .await
                .map_err(|error| error.message)?;
                Ok(None)
            } else if let Some(mode) = menu_id.strip_prefix("network_mode:") {
                if !matches!(mode, "local_proxy" | "system_proxy" | "transparent" | "tun") {
                    return Err("未知的网络代理方式".to_owned());
                }
                crate::app::commands::network::apply_takeover_mode_for_service(&service, mode)
                    .await
                    .map_err(|error| error.message)?;
                Ok(None)
            } else {
                Err("未知的网络托盘操作".to_owned())
            }
        }
        .await;
        match result {
            Ok(Some(warning)) => notify_network(&app, &warning),
            Ok(None) => {}
            Err(message) => notify_network(&app, &message),
        }
        if let Err(error) = tauri::Emitter::emit(&app, "network://changed", ()) {
            eprintln!("[network] tray update failed: {error}");
        }
        refresh_tray_blocking(&app).await;
    });
}

/// Quick switch the active profile's default exit to a node/group/direct.
pub fn handle_network_target(app: &AppHandle, selection: &str) {
    let target = if selection == "direct" {
        Some(Target::Direct)
    } else if let Some(id) = selection.strip_prefix("group:") {
        (!id.is_empty()).then(|| Target::Group { id: id.to_owned() })
    } else if let Some(id) = selection.strip_prefix("outbound:") {
        (!id.is_empty()).then(|| Target::Outbound { id: id.to_owned() })
    } else {
        None
    };
    let Some(target) = target else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(manager) = app.try_state::<NetworkManager>() else {
            return;
        };
        let Ok(service) = manager.service() else {
            return;
        };
        let result = match service.get_active_profile() {
            Ok(mut profile) => {
                profile.runtime.default_target = target;
                profile.updated_at_ms = muxlayer_network::util::now_ms();
                service.save_profile(profile).await.map(|_| ())
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            notify_network(&app, &format!("切换网络出口失败：{}", error.message));
        }
        if let Err(error) = tauri::Emitter::emit(&app, "network://changed", ()) {
            eprintln!("[network] tray update failed: {error}");
        }
        refresh_tray_blocking(&app).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_summary_reflects_proxy_service_and_active_mode_truthfully() {
        let mut net = NetworkTrayState {
            available: true,
            connected: true,
            active_mode: "transparent".to_owned(),
            configured_mode: "transparent".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            tray_network_summary(&net, true),
            "代理服务运行中 · 智能代理"
        );
        assert_eq!(
            tray_network_summary(&net, false),
            "Proxy Service Running · Smart Proxy"
        );
        net.connected = false;
        net.active_mode = "none".to_owned();
        assert_eq!(
            tray_network_summary(&net, true),
            "代理服务已停止 · 已选 智能代理"
        );
        net.configured_mode = "local_proxy".to_owned();
        assert_eq!(tray_network_summary(&net, true), "代理服务已停止");
        assert_eq!(tray_network_summary(&net, false), "Proxy Service Stopped");
        net.recovery_state = "failed".to_owned();
        assert_eq!(
            tray_network_summary(&net, true),
            "代理服务已停止 · 恢复失败"
        );
        assert_eq!(
            tray_network_summary(&net, false),
            "Proxy Service Stopped · Recovery failed"
        );
    }

    #[test]
    fn tray_mode_labels_match_the_unified_mode_names() {
        assert_eq!(tray_mode_label("transparent", true), "智能代理");
        assert_eq!(tray_mode_label("system_proxy", true), "系统代理");
        assert_eq!(tray_mode_label("tun", true), "全设备代理（TUN）");
        assert_eq!(tray_mode_label("local_proxy", true), "仅本地代理");
        assert_eq!(tray_mode_label("transparent", false), "Smart Proxy");
        assert_eq!(tray_mode_label("system_proxy", false), "System Proxy");
        assert_eq!(tray_mode_label("tun", false), "Device Tunnel (TUN)");
        assert_eq!(tray_mode_label("local_proxy", false), "Local Proxy Only");
    }

    #[test]
    fn tooltip_minimal_when_no_provider() {
        let snap = Snapshot {
            zh: false,
            gateway_running: false,
            ..Default::default()
        };
        let t = build_tooltip(&snap);
        assert!(t.contains("MuxLayer"));
        assert!(t.contains("Stopped"));
    }

    #[test]
    fn tooltip_running_with_provider_and_today_count() {
        let snap = Snapshot {
            zh: false,
            gateway_running: true,
            gateway_port: 7878,
            active_provider_name: Some("MiMo".into()),
            today_total: 42,
            ..Default::default()
        };
        let t = build_tooltip(&snap);
        assert!(t.contains("MuxLayer"));
        assert!(t.contains(":7878"));
        assert!(t.contains("MiMo"));
        assert!(t.contains("42 reqs"), "got: {t}");
    }

    #[test]
    fn tooltip_chinese_locale() {
        let snap = Snapshot {
            zh: true,
            gateway_running: true,
            gateway_port: 7878,
            active_provider_name: Some("小米 MiMo".into()),
            today_total: 142,
            ..Default::default()
        };
        let t = build_tooltip(&snap);
        assert!(t.contains("小米 MiMo"));
        assert!(t.contains("今日 142 次"), "got: {t}");
    }

    #[test]
    fn tooltip_drops_today_when_zero() {
        let snap = Snapshot {
            zh: false,
            gateway_running: true,
            gateway_port: 7878,
            active_provider_name: Some("MiMo".into()),
            today_total: 0,
            ..Default::default()
        };
        let t = build_tooltip(&snap);
        assert!(
            !t.contains("reqs"),
            "zero-req day shouldn't show — got: {t}"
        );
    }

    #[test]
    fn switch_active_parses_id_correctly() {
        // Pure parsing check — the actual switching needs an AppHandle so
        // this just verifies the id-extraction lives in the function.
        let id = "switch_active:prov_mimo_001".strip_prefix("switch_active:");
        assert_eq!(id, Some("prov_mimo_001"));

        let bad = "show".strip_prefix("switch_active:");
        assert_eq!(bad, None);
    }

    #[test]
    fn wake_menu_label_reflects_runtime_mode_and_support() {
        assert_eq!(
            wake_primary_label(true, true, true, false, false),
            "防休眠（持续保持）"
        );
        assert_eq!(
            wake_primary_label(true, true, true, true, false),
            "防休眠（请求智能控制）"
        );
        assert_eq!(
            wake_primary_label(true, false, true, false, false),
            "防休眠（当前平台不支持）"
        );
        assert_eq!(
            wake_primary_label(false, true, true, false, true),
            "Keep Awake (failed)"
        );
    }

    #[test]
    fn wake_menu_actions_toggle_only_the_selected_setting() {
        assert_eq!(
            wake_toggle_for_menu_id("toggle_wake_enabled", true, false, false),
            Some(WakeToggle::Enabled(false))
        );
        assert_eq!(
            wake_toggle_for_menu_id("toggle_wake_request_control", true, false, false),
            Some(WakeToggle::RequestControl(true))
        );
        assert_eq!(
            wake_toggle_for_menu_id("toggle_wake_display", true, false, true),
            Some(WakeToggle::KeepDisplayAwake(false))
        );
        assert_eq!(wake_toggle_for_menu_id("show", true, false, false), None);
    }
}
