use super::ScreenshotSettings;
use std::ffi::{c_char, CStr, CString};
use tauri_plugin_global_shortcut::{Modifiers, Shortcut};

extern "C" {
    fn mux_shot_start(json: *const c_char);
    fn mux_shot_stop();
    fn mux_shot_authorized() -> bool;
    fn mux_shot_permission();
    fn mux_shot_folder() -> *const c_char;
    fn mux_shot_check_key(
        key: *const c_char,
        control: bool,
        command: bool,
        alt: bool,
        shift: bool,
    ) -> i32;
}

pub fn available(key: Shortcut) -> Result<bool, String> {
    let name = CString::new(key.key.to_string()).map_err(|e| e.to_string())?;
    let status = unsafe {
        mux_shot_check_key(
            name.as_ptr(),
            key.mods.contains(Modifiers::CONTROL),
            key.mods.intersects(Modifiers::SUPER | Modifiers::META),
            key.mods.contains(Modifiers::ALT),
            key.mods.contains(Modifiers::SHIFT),
        )
    };
    match status {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(format!("无法检查快捷键 {key}（{status}），请换一个组合键")),
    }
}

pub fn start(s: &ScreenshotSettings) -> Result<(), String> {
    let bytes = serde_json::to_vec(s).map_err(|e| e.to_string())?;
    let json = CString::new(bytes).map_err(|e| e.to_string())?;
    // The native entry point copies options before starting the asynchronous capture.
    unsafe { mux_shot_start(json.as_ptr()) };
    Ok(())
}

pub fn stop() {
    unsafe { mux_shot_stop() }
}
pub fn authorized() -> Option<bool> {
    Some(unsafe { mux_shot_authorized() })
}
pub fn permission() {
    unsafe { mux_shot_permission() }
}
pub fn folder() -> Result<Option<String>, String> {
    // The panel returns an autoreleased NSString. Copy its bytes before leaving the UI event.
    let ptr = unsafe { mux_shot_folder() };
    if ptr.is_null() {
        return Ok(None);
    }
    Ok(Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_str()
            .map_err(|e| e.to_string())?
            .to_owned(),
    ))
}
