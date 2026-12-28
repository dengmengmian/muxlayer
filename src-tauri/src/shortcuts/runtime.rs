use super::{ShortcutAction, ShortcutConflict, ShortcutEvidence};
use crate::errors::AppError;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
pub fn parse_shortcut(combination: &str) -> Result<tauri_plugin_global_shortcut::Shortcut, String> {
    let invalid = "请使用包含 Control、Command 或 Alt 的组合键";
    if combination.len() > 64
        || !combination
            .split('+')
            .any(|k| matches!(k, "Control" | "Command" | "Alt"))
    {
        return Err(invalid.into());
    }
    let key: tauri_plugin_global_shortcut::Shortcut = combination
        .parse()
        .map_err(|_| "不支持该按键，请换一个组合键".to_string())?;
    #[cfg(windows)]
    {
        use tauri_plugin_global_shortcut::Code;
        // F12 is reserved. global-hotkey maps NumpadEqual to E on Windows.
        if matches!(key.key, Code::F12 | Code::NumpadEqual) {
            return Err("Windows 不支持将该键用作全局快捷键".into());
        }
    }
    Ok(key)
}

fn occupied(combination: &str) -> String {
    format!("{combination} 已被占用，请更换组合键，或在其他应用中关闭该快捷键")
}

#[path = "owners.rs"]
mod owners;
pub use owners::shortcut;

#[cfg(windows)]
fn windows_reserved() -> ShortcutConflict {
    ShortcutConflict {
        owner: Some("Windows".into()),
        evidence: ShortcutEvidence::System,
    }
}

fn probe_shortcut(app: &AppHandle, key: Shortcut) -> Result<Option<ShortcutConflict>, String> {
    #[cfg(windows)]
    if platform::reserved(key) {
        return Ok(Some(windows_reserved()));
    }
    if let Some(owner) = local_owner(app, key) {
        return Ok(Some(ShortcutConflict {
            owner: Some(owner.into()),
            evidence: ShortcutEvidence::Registered,
        }));
    }
    #[cfg(target_os = "macos")]
    return platform::probe(key);
    #[cfg(not(target_os = "macos"))]
    {
        // No capture handler during a probe. The plugin flattens the native
        // AlreadyRegistered error into a string, so keep other failures distinct.
        let shortcuts = app.global_shortcut();
        match shortcuts.register(key) {
            Ok(()) => {}
            Err(tauri_plugin_global_shortcut::Error::GlobalHotkey(reason))
                if reason.starts_with("HotKey already registered:") =>
            {
                #[cfg(windows)]
                if key
                    .mods
                    .contains(tauri_plugin_global_shortcut::Modifiers::SUPER)
                {
                    return Ok(Some(windows_reserved()));
                }
                return Ok(Some(owners::unknown()));
            }
            Err(e) => return Err(format!("{key} 无法注册（{e}）")),
        }
        shortcuts
            .unregister(key)
            .map_err(|e| format!("无法释放测试快捷键 {key}（{e}）"))?;
        Ok(None)
    }
}

#[cfg(any(target_os = "macos", windows))]
use platform::Priority;
#[cfg(target_os = "linux")]
type Priority = ();

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    #[cfg(feature = "screenshot")]
    Screenshot,
    #[cfg(feature = "clipboard-history")]
    Clipboard,
}

impl Target {
    fn settings_window(self) -> &'static str {
        match self {
            #[cfg(feature = "screenshot")]
            Self::Screenshot => "main",
            #[cfg(feature = "clipboard-history")]
            Self::Clipboard => "clipboard-settings",
        }
    }

    fn name(self) -> &'static str {
        match (self, crate::is_chinese_locale_pub()) {
            #[cfg(feature = "screenshot")]
            (Self::Screenshot, true) => "MuxLayer 截图",
            #[cfg(feature = "screenshot")]
            (Self::Screenshot, false) => "MuxLayer Screenshot",
            #[cfg(feature = "clipboard-history")]
            (Self::Clipboard, true) => "MuxLayer 剪贴板",
            #[cfg(feature = "clipboard-history")]
            (Self::Clipboard, false) => "MuxLayer Clipboard",
        }
    }

    fn trigger(self, app: &AppHandle) {
        match self {
            #[cfg(feature = "screenshot")]
            Self::Screenshot => crate::screenshot::trigger(app),
            #[cfg(feature = "clipboard-history")]
            Self::Clipboard => crate::clipboard::window::toggle_clipboard_panel(app),
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn dispatch(self, app: AppHandle) {
        // Window work must not block either OS keyboard callback.
        tauri::async_runtime::spawn(async move { self.trigger(&app) });
    }

    #[cfg(target_os = "macos")]
    fn callback(self) -> extern "C" fn() {
        #[cfg(feature = "screenshot")]
        extern "C" fn screenshot() {
            pressed(Target::Screenshot)
        }
        #[cfg(feature = "clipboard-history")]
        extern "C" fn clipboard() {
            pressed(Target::Clipboard)
        }
        fn pressed(target: Target) {
            ACTIVE.with_borrow(|slots| {
                if let Some(slot) = slots
                    .iter()
                    .find(|s| s.target == target && s.priority.is_some())
                {
                    target.dispatch(slot.app.clone());
                }
            })
        }
        match self {
            #[cfg(feature = "screenshot")]
            Self::Screenshot => screenshot,
            #[cfg(feature = "clipboard-history")]
            Self::Clipboard => clipboard,
        }
    }
}

// Both native hooks and synchronous settings commands run on the UI thread.
// A priority hook doesn't appear in the global-shortcut plugin's registry.
struct Binding {
    target: Target,
    key: Shortcut,
    priority: Option<Priority>,
    #[cfg(any(target_os = "macos", windows))]
    app: AppHandle,
}

thread_local! {
    static ACTIVE: std::cell::RefCell<Vec<Binding>> = const { std::cell::RefCell::new(Vec::new()) };
    static RECORDER_OWNER: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn active_target(key: Shortcut) -> Option<Target> {
    ACTIVE.with_borrow(|slots| slots.iter().find(|s| s.key == key).map(|s| s.target))
}

fn local_owner(app: &AppHandle, key: Shortcut) -> Option<&'static str> {
    active_target(key).map(Target::name).or_else(|| {
        app.global_shortcut()
            .is_registered(key)
            .then_some("MuxLayer")
    })
}

pub fn check_inactive(app: &AppHandle, combination: &str, takeover: bool) -> Result<(), String> {
    if combination.is_empty() {
        return Ok(());
    }
    let conflict = probe_shortcut(app, parse_shortcut(combination)?)?;
    if conflict.is_some_and(|c| {
        !takeover
            || matches!(
                c.evidence,
                ShortcutEvidence::Registered | ShortcutEvidence::System
            )
    }) {
        return Err(occupied(combination));
    }
    Ok(())
}

fn register(app: &AppHandle, target: Target, key: Shortcut) -> Result<(), String> {
    #[cfg(windows)]
    if platform::reserved(key) {
        return Err("此组合键由 Windows 保留，请换一个组合键".into());
    }
    #[cfg(target_os = "macos")]
    if platform::probe(key)?.is_some() {
        return Err(occupied(&key.to_string()));
    }
    app.global_shortcut()
        .on_shortcut(key, move |app, _, event| {
            if event.state == ShortcutState::Pressed {
                target.trigger(app);
            }
        })
        .map_err(|e| format!("无法注册 {key}，可能已被占用，请换一个组合键（{e}）"))
}

fn prepare(
    app: &AppHandle,
    target: Target,
    combination: &str,
    takeover: bool,
) -> Result<Binding, String> {
    let key = parse_shortcut(combination)?;
    if let Some(owner) = local_owner(app, key) {
        return Err(format!("{combination} 已被 {owner} 占用，请换一个组合键"));
    }
    let priority = if takeover {
        #[cfg(any(target_os = "macos", windows))]
        {
            Some(platform::priority(key, target)?)
        }
        #[cfg(target_os = "linux")]
        return Err("当前平台无法接管已占用的快捷键".into());
    } else {
        register(app, target, key)?;
        None
    };
    Ok(Binding {
        target,
        key,
        priority,
        #[cfg(any(target_os = "macos", windows))]
        app: app.clone(),
    })
}

// Reserve the replacement before releasing the old key. Keep old native hooks
// alive until persistence succeeds, and undo plugin changes on failure.
pub fn replace(
    app: &AppHandle,
    target: Target,
    combination: &str,
    takeover: bool,
    save: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    let old = ACTIVE.with_borrow(|slots| {
        slots
            .iter()
            .find(|s| s.target == target && s.priority.is_none())
            .map(|s| s.key)
    });
    let new = if combination.is_empty() {
        None
    } else {
        Some(
            prepare(app, target, combination, takeover)
                .map_err(|e| AppError::new("shortcut", e))?,
        )
    };
    let mut removed = false;
    let result = (|| {
        if let Some(key) = old {
            app.global_shortcut()
                .unregister(key)
                .map_err(|e| AppError::new("shortcut", e.to_string()))?;
            removed = true;
        }
        save()
    })();
    if let Err(mut error) = result {
        if let Some(binding) = new.filter(|s| s.priority.is_none()) {
            if let Err(e) = app.global_shortcut().unregister(binding.key) {
                error
                    .message
                    .push_str(&format!(" · 无法释放新快捷键（{e}）"));
            }
        }
        if let Some(key) = old.filter(|_| removed) {
            if let Err(e) = register(app, target, key) {
                ACTIVE.with_borrow_mut(|slots| slots.retain(|s| s.target != target));
                error
                    .message
                    .push_str(&format!(" · 无法恢复原快捷键（{e}）"));
            }
        }
        return Err(error);
    }
    ACTIVE.with_borrow_mut(|slots| {
        slots.retain(|s| s.target != target);
        slots.extend(new);
    });
    Ok(())
}

pub(super) fn record(
    view: &tauri::Webview,
    channel: tauri::ipc::Channel<String>,
) -> Result<bool, String> {
    if !view.window().is_focused().map_err(|e| e.to_string())? {
        return Err("请回到设置窗口录入快捷键".into());
    }
    let started = start_recording(view, channel)?;
    RECORDER_OWNER.set(started.then(|| view.label().to_owned()));
    Ok(started)
}

fn start_recording(
    view: &tauri::Webview,
    channel: tauri::ipc::Channel<String>,
) -> Result<bool, String> {
    #[cfg(windows)]
    return platform::record(
        view.window().hwnd().map_err(|e| e.to_string())?.0 as _,
        channel,
    );
    #[cfg(not(windows))]
    let _ = (view, channel);
    #[cfg(target_os = "macos")]
    return platform::record();
    #[cfg(target_os = "linux")]
    Ok(false)
}

pub fn end_recording(label: &str) -> Result<(), String> {
    if !RECORDER_OWNER.with_borrow(|owner| owner.as_deref() == Some(label)) {
        return Ok(());
    }
    RECORDER_OWNER.set(None);
    #[cfg(any(target_os = "macos", windows))]
    return platform::end_recording();
    #[cfg(target_os = "linux")]
    Ok(())
}

pub fn action(label: &str, action: ShortcutAction) -> Result<(), String> {
    match action {
        ShortcutAction::EndRecording => end_recording(label),
        ShortcutAction::RecordingPermission => {
            #[cfg(target_os = "macos")]
            return platform::recording_permission();
            #[cfg(not(target_os = "macos"))]
            Err("当前平台无需辅助功能权限".into())
        }
    }
}
