use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardSequenceNumber, OpenClipboard,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::{classify_text, CapturedItem};
use crate::clipboard::types::EntryKind;

pub fn clipboard_supported() -> bool {
    true
}

pub fn read_change_count() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn read_clipboard(_ignore_transient: bool, _ignore_concealed: bool) -> Option<CapturedItem> {
    let text = read_unicode_text()?;
    let sequence = read_change_count();
    let kind = classify_text(&text);
    Some(CapturedItem {
        sequence,
        kind,
        bytes: text.into_bytes(),
        source_app: None,
        skip_reason: None,
    })
}

pub fn write_text_to_clipboard(text: &str) -> Result<u32, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::{
        EmptyClipboard, SetClipboardData, CF_UNICODETEXT,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    unsafe {
        if OpenClipboard(0) == 0 {
            return Err("OpenClipboard failed".into());
        }
        let _ = EmptyClipboard();
        let wide: Vec<u16> = OsStr::new(text).encode_wide().chain([0]).collect();
        let size = wide.len() * 2;
        let handle = GlobalAlloc(GMEM_MOVEABLE, size) as HANDLE;
        if handle.is_null() {
            let _ = CloseClipboard();
            return Err("GlobalAlloc failed".into());
        }
        let ptr = GlobalLock(handle) as *mut u16;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(handle);
        if SetClipboardData(CF_UNICODETEXT, handle).is_null() {
            let _ = CloseClipboard();
            return Err("SetClipboardData failed".into());
        }
        let _ = CloseClipboard();
    }
    Ok(read_change_count())
}

fn read_unicode_text() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{GetClipboardData, CF_UNICODETEXT};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    unsafe {
        if OpenClipboard(0) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            let _ = CloseClipboard();
            return None;
        }
        let ptr = GlobalLock(handle) as *const u16;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        GlobalUnlock(handle);
        let _ = CloseClipboard();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

#[allow(dead_code)]
fn foreground_hwnd() -> isize {
    unsafe { GetForegroundWindow() as isize }
}
