use super::{CapturedItem, PasteTarget};

pub fn pick_application() -> Result<Option<String>, String> {
    Err("该系统不支持选择应用".into())
}
pub fn clipboard_supported() -> bool {
    false
}

pub fn read_change_count() -> u32 {
    0
}

pub fn read_clipboard(_ignore_transient: bool, _ignore_concealed: bool) -> Option<CapturedItem> {
    None
}

pub fn write_text_to_clipboard(_text: &str) -> Result<u32, String> {
    Err("clipboard unsupported on this platform".into())
}

pub fn capture_paste_target() -> Option<PasteTarget> {
    None
}

pub fn dispatch_paste_to_target(_target: &PasteTarget, _seq: u32) -> Result<(), String> {
    Err("clipboard unsupported on this platform".into())
}

pub fn accessibility_trusted() -> bool {
    true
}

pub fn paste_dispatch_status() -> (bool, Option<String>) {
    (true, None)
}

pub fn prompt_accessibility_if_needed() {}

pub fn request_paste_accessibility_prompt() -> bool {
    true
}

pub fn open_accessibility_settings() {}

pub fn write_image(_bytes: &[u8]) -> Result<u32, String> {
    Err("unsupported".into())
}

pub fn write_rich(_text: &str, _format: u8, _raw: &[u8]) -> Result<u32, String> {
    Err("unsupported".into())
}
