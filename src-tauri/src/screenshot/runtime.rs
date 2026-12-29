use super::{read, validate, ScreenshotAction, ScreenshotSettings, ScreenshotStatus};
use crate::shortcuts::{self, Target};
use std::{path::PathBuf, sync::Mutex};
use tauri::{AppHandle, Manager};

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

pub fn setup(app: &AppHandle, path: PathBuf) {
    #[cfg(any(target_os = "macos", windows))]
    super::text::setup(app);
    let (mut settings, mut error) = match read(&path) {
        Ok(s) => (s, None),
        Err(e) => (ScreenshotSettings::default(), Some(e)),
    };
    let shortcut_supported =
        !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some());
    if settings.enabled && shortcut_supported {
        if let Err(e) = shortcuts::replace(
            app,
            Target::Screenshot,
            &settings.shortcut,
            settings.takeover,
            || Ok(()),
        ) {
            settings.enabled = false;
            error = Some(e.message);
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
    let changed = old.shortcut != next.shortcut || old.takeover != next.takeover;
    let bytes = serde_json::to_vec_pretty(next).map_err(|e| e.to_string())?;
    let save = || {
        crate::fsutil::atomic_write(&state.path, &bytes, Some(0o600))
            .map_err(|e| crate::errors::AppError::new("screenshot_settings", e.to_string()))
    };
    if shortcut_supported && (old.enabled != next.enabled || (changed && next.enabled)) {
        let key = if next.enabled { &next.shortcut } else { "" };
        return shortcuts::replace(app, Target::Screenshot, key, next.takeover, save)
            .map_err(|e| e.message);
    }
    if shortcut_supported && changed {
        shortcuts::check_inactive(app, &next.shortcut, next.takeover)?;
    }
    save().map_err(|e| e.message)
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
