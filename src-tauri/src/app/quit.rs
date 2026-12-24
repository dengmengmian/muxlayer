//! 退出应用前的最后一道确认:界面上有没保存的修改时,先问一声。
//!
//! Cmd+Q 和托盘「退出」都走 [`request`]。关窗口只是隐藏,修改还在,不用问。

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::app::events::QuitRequested;
use crate::app::state::AppState;

/// macOS 应用菜单里「退出」的 id。
pub const MENU_ID: &str = "app_quit";

#[derive(Debug, Default)]
pub struct QuitGuard {
    has_unsaved_changes: AtomicBool,
    is_asking: AtomicBool,
}

impl QuitGuard {
    pub fn set_unsaved_changes(&self, has_unsaved_changes: bool) {
        self.has_unsaved_changes
            .store(has_unsaved_changes, Ordering::SeqCst);
        self.is_asking.store(false, Ordering::SeqCst);
    }

    pub fn cancel(&self) {
        self.is_asking.store(false, Ordering::SeqCst);
    }

    /// 可以直接退出返回 true;要先问用户返回 false。
    ///
    /// 正在问的时候又要求退出,说明界面可能卡住了或用户很确定,不再拦。
    pub fn can_quit_now(&self) -> bool {
        !self.has_unsaved_changes.load(Ordering::SeqCst)
            || self.is_asking.swap(true, Ordering::SeqCst)
    }
}

/// 用户要退出。有没保存的修改就把主窗口叫出来问,否则直接退出。
pub fn request(app: &AppHandle) {
    if app.state::<QuitGuard>().can_quit_now() {
        quit_now(app);
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    if let Err(error) = QuitRequested.emit(app) {
        // 问不出去就不能一直拦着。
        eprintln!("[quit] cannot ask about unsaved changes: {error}");
        quit_now(app);
    }
}

pub fn quit_now(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // 先恢复网络中心接管的系统代理并停止本地监听,再退出。失败不阻塞退出,
        // 恢复 journal 保留给下次启动恢复。
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::app::transparent_host::stop(""),
        )
        .await;
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::app::transparent_host::tun_stop(""),
        )
        .await;
        #[cfg(debug_assertions)]
        if crate::app::dev_tun::enabled() {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                crate::app::dev_tun::stop(),
            )
            .await;
        }
        if let Some(network) = app.try_state::<crate::app::network::NetworkManager>() {
            if let Ok(service) = network.service() {
                let _ = service.shutdown_cleanup().await;
            }
        }
        let state: tauri::State<'_, AppState> = app.state();
        state.wake.shutdown();
        // 网关没在运行时会返回错误,不影响退出。
        let _ = crate::app::commands::stop_gateway(app.clone(), state).await;
        app.exit(0);
    });
}

/// 系统默认菜单里的「退出」会直接结束进程,没有机会询问,所以换成自己的菜单项。
#[cfg(target_os = "macos")]
pub fn app_menu(app: &AppHandle, is_chinese: bool) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItemBuilder};

    let menu = Menu::default(app)?;
    let items = menu.items()?;
    let Some(app_submenu) = items.first().and_then(|item| item.as_submenu()) else {
        return Ok(menu);
    };
    let Some(last_index) = app_submenu.items()?.len().checked_sub(1) else {
        return Ok(menu);
    };
    let label = if is_chinese {
        "退出 MuxLayer"
    } else {
        "Quit MuxLayer"
    };
    let quit = MenuItemBuilder::with_id(MENU_ID, label)
        .accelerator("CmdOrCtrl+Q")
        .build(app)?;
    app_submenu.remove_at(last_index)?;
    app_submenu.append(&quit)?;
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quits_at_once_when_nothing_is_unsaved() {
        let guard = QuitGuard::default();
        assert!(guard.can_quit_now());
    }

    #[test]
    fn asks_first_when_there_are_unsaved_changes() {
        let guard = QuitGuard::default();
        guard.set_unsaved_changes(true);
        assert!(!guard.can_quit_now());
    }

    /// 界面卡死时用户也得能退出:正在问的时候再按一次就退。
    #[test]
    fn a_second_request_while_asking_quits() {
        let guard = QuitGuard::default();
        guard.set_unsaved_changes(true);
        assert!(!guard.can_quit_now());
        assert!(guard.can_quit_now());
    }

    #[test]
    fn asks_again_after_the_user_chose_to_stay() {
        let guard = QuitGuard::default();
        guard.set_unsaved_changes(true);
        assert!(!guard.can_quit_now());
        guard.cancel();
        assert!(!guard.can_quit_now());
    }

    #[test]
    fn stops_asking_once_the_changes_are_saved() {
        let guard = QuitGuard::default();
        guard.set_unsaved_changes(true);
        guard.set_unsaved_changes(false);
        assert!(guard.can_quit_now());
    }
}
