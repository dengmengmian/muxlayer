use super::CapturedItem;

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
