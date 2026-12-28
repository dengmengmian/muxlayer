use super::{read, validate, ScreenshotAction, ScreenshotSettings, ScreenshotStatus};
use std::{path::PathBuf, sync::Mutex};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

struct Runtime {
    path: PathBuf,
    current: Mutex<ScreenshotStatus>,
}

fn check_shortcut(app: &AppHandle, combination: &str) -> Result<Shortcut, String> {
    let key = combination.parse::<Shortcut>().map_err(|e| e.to_string())?;
    if app.global_shortcut().is_registered(key) {
        return Err(format!(
            "{combination} 已被 MuxLayer 的其他功能占用，请换一个组合键"
        ));
    }
    #[cfg(target_os = "macos")]
    if !platform::available(key)? {
        return Err(format!(
            "{combination} 已被占用，请更换组合键，或在其他应用中关闭该快捷键"
        ));
    }
    Ok(key)
}

fn register(app: &AppHandle, combination: &str) -> Result<(), String> {
    let key = check_shortcut(app, combination)?;
    app.global_shortcut()
        .on_shortcut(key, |app, _, event| {
            if event.state == ShortcutState::Pressed {
                trigger(app);
            }
        })
        .map_err(|e| format!("无法注册 {combination}，可能已被占用，请换一个组合键（{e}）"))
}

fn unregister(app: &AppHandle, key: &str) -> Result<(), String> {
    app.global_shortcut()
        .unregister(key)
        .map_err(|e| e.to_string())
}

pub fn setup(app: &AppHandle, path: PathBuf) {
    let (mut settings, mut error) = match read(&path) {
        Ok(s) => (s, None),
        Err(e) => (ScreenshotSettings::default(), Some(e)),
    };
    let shortcut_supported =
        !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some());
    if settings.enabled && shortcut_supported {
        if let Err(e) = register(app, &settings.shortcut) {
            settings.enabled = false;
            error = Some(e);
        }
    }
    if let Some(e) = &error {
        eprintln!("[screenshot] {e}");
    }
    let current = Mutex::new(ScreenshotStatus {
        settings,
        platform: std::env::consts::OS.into(),
        authorized: None,
        shortcut_supported,
        error,
    });
    app.manage(Runtime { path, current });
}

pub fn enabled(app: &AppHandle) -> bool {
    app.try_state::<Runtime>()
        .is_some_and(|r| r.current.lock().is_ok_and(|s| s.settings.enabled))
}

fn apply(
    app: &AppHandle,
    state: &Runtime,
    old: &ScreenshotSettings,
    shortcut_supported: bool,
    next: &ScreenshotSettings,
) -> Result<(), String> {
    validate(next)?;
    let changed = old.shortcut != next.shortcut;
    let add = shortcut_supported && next.enabled && (!old.enabled || changed);
    let remove = shortcut_supported && old.enabled && (!next.enabled || changed);
    let bytes = serde_json::to_vec_pretty(next).map_err(|e| e.to_string())?;
    // Reserve the new key before releasing the existing shortcut.
    if add {
        register(app, &next.shortcut)?;
    } else if shortcut_supported && changed && !old.enabled && !next.enabled {
        check_shortcut(app, &next.shortcut)?;
    }
    let mut removed = false;
    let result = (|| {
        if remove {
            unregister(app, &old.shortcut)?;
            removed = true;
        }
        crate::fsutil::atomic_write(&state.path, &bytes, Some(0o600)).map_err(|e| e.to_string())
    })();
    if let Err(cause) = result {
        let mut errors = vec![cause];
        if add {
            if let Err(e) = unregister(app, &next.shortcut) {
                errors.push(e);
            }
        }
        if removed {
            if let Err(e) = register(app, &old.shortcut) {
                errors.push(e);
            }
        }
        return Err(errors.join(" · "));
    }
    Ok(())
}

pub fn settings(
    app: &AppHandle,
    update: Option<ScreenshotSettings>,
) -> Result<ScreenshotStatus, String> {
    let state = app.state::<Runtime>();
    let mut status = state.current.lock().map_err(|e| e.to_string())?;
    let mut refresh = false;
    if let Some(next) = update {
        apply(
            app,
            &state,
            &status.settings,
            status.shortcut_supported,
            &next,
        )?;
        refresh = next.enabled != status.settings.enabled;
        status.error = None;
        status.settings = next;
    }
    let mut result = status.clone();
    drop(status);
    if refresh {
        if !result.settings.enabled {
            platform::stop();
        }
        crate::app::tray::refresh_tray(app);
    }
    result.authorized = platform::authorized();
    Ok(result)
}

// Hotkey and tray callbacks can arrive outside the UI thread.
pub fn trigger(app: &AppHandle) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || {
        if let Err(e) = action(&handle, ScreenshotAction::Start) {
            eprintln!("[screenshot] {e}");
        }
    }) {
        eprintln!("[screenshot] {e}");
    }
}

pub fn action(app: &AppHandle, action: ScreenshotAction) -> Result<Option<String>, String> {
    match action {
        ScreenshotAction::Folder => return platform::folder(),
        ScreenshotAction::Permission => platform::permission(),
        ScreenshotAction::Start => {
            let state = app.state::<Runtime>();
            let options = state
                .current
                .lock()
                .map_err(|e| e.to_string())?
                .settings
                .clone();
            if !options.enabled {
                return Err("请先启用截图".into());
            }
            platform::start(&options)?;
        }
    }
    Ok(None)
}
