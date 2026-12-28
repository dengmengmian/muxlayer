use super::{owners, ShortcutConflict, ShortcutEvidence};
use std::ffi::{c_char, CStr, CString};
use tauri_plugin_global_shortcut::{Modifiers, Shortcut};

extern "C" {
    fn mux_shot_priority(
        name: *const c_char,
        control: bool,
        command: bool,
        alt: bool,
        shift: bool,
        fire: extern "C" fn(),
    ) -> *mut std::ffi::c_void;
    fn mux_shot_release(binding: *mut std::ffi::c_void);
    fn mux_shot_record(enable: bool) -> bool;
    fn mux_shot_record_permission() -> bool;
    fn mux_shot_configured_owners(
        key: *const c_char,
        control: bool,
        command: bool,
        alt: bool,
        shift: bool,
    ) -> *mut c_char;
    fn mux_shot_check_key(
        key: *const c_char,
        control: bool,
        command: bool,
        alt: bool,
        shift: bool,
    ) -> i32;
}

pub(super) struct Priority(*mut std::ffi::c_void);

impl Drop for Priority {
    fn drop(&mut self) {
        unsafe { mux_shot_release(self.0) };
    }
}

pub(super) fn priority(key: Shortcut, target: super::Target) -> Result<Priority, String> {
    if probe(key)?.is_some_and(|c| c.evidence == ShortcutEvidence::System) {
        return Err("此快捷键由 macOS 保留，请换一个组合键".into());
    }
    let name = CString::new(key.key.to_string()).map_err(|e| e.to_string())?;
    let ptr = unsafe {
        mux_shot_priority(
            name.as_ptr(),
            key.mods.contains(Modifiers::CONTROL),
            key.mods.intersects(Modifiers::SUPER | Modifiers::META),
            key.mods.contains(Modifiers::ALT),
            key.mods.contains(Modifiers::SHIFT),
            target.callback(),
        )
    };
    if ptr.is_null() {
        return Err("无法接管此快捷键，请检查 MuxLayer 的辅助功能权限或更换组合键".into());
    }
    Ok(Priority(ptr))
}

pub fn record() -> Result<bool, String> {
    Ok(unsafe { mux_shot_record(true) })
}

pub fn end_recording() -> Result<(), String> {
    if !unsafe { mux_shot_record(false) } {
        return Err("无法恢复系统快捷键".into());
    }
    Ok(())
}

pub fn recording_permission() -> Result<(), String> {
    if !unsafe { mux_shot_record_permission() } {
        return Err("无法打开辅助功能设置".into());
    }
    Ok(())
}

pub fn configured_owners(key: Shortcut) -> Vec<String> {
    let name = CString::new(key.key.to_string()).expect("physical key code");
    unsafe {
        let names = mux_shot_configured_owners(
            name.as_ptr(),
            key.mods.contains(Modifiers::CONTROL),
            key.mods.intersects(Modifiers::SUPER | Modifiers::META),
            key.mods.contains(Modifiers::ALT),
            key.mods.contains(Modifiers::SHIFT),
        );
        if names.is_null() {
            return Vec::new();
        }
        let owners = CStr::from_ptr(names).to_string_lossy().into_owned();
        libc::free(names.cast());
        vec![owners]
    }
}

pub fn probe(key: Shortcut) -> Result<Option<ShortcutConflict>, String> {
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
        0 => Ok(None),
        1 => Ok(Some(owners::unknown())),
        2 => Ok(Some(ShortcutConflict {
            owner: Some("macOS".into()),
            evidence: ShortcutEvidence::System,
        })),
        -50 => Err("macOS 不支持将该键用作全局快捷键".into()),
        _ => Err(format!("无法检查快捷键 {key}（{status}），请换一个组合键")),
    }
}
