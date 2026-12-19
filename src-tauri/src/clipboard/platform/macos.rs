#![allow(unused_unsafe)]

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;

use super::{classify_text, CapturedItem};
use crate::clipboard::types::EntryKind;

pub fn clipboard_supported() -> bool {
    true
}

pub fn read_change_count() -> u32 {
    unsafe { NSPasteboard::generalPasteboard().changeCount() as u32 }
}

pub fn read_clipboard(ignore_transient: bool, _ignore_concealed: bool) -> Option<CapturedItem> {
    let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
    let sequence = unsafe { pasteboard.changeCount() } as u32;

    if ignore_transient {
        let types = unsafe { pasteboard.types() };
        if let Some(list) = types {
            let transient = NSString::from_str("org.nspasteboard.TransientType");
            if list.containsObject(&transient) {
                return Some(CapturedItem {
                    sequence,
                    kind: EntryKind::PlainText,
                    bytes: Vec::new(),
                    source_app: None,
                    skip_reason: Some("transient".into()),
                });
            }
        }
    }

    let data = unsafe { pasteboard.stringForType(NSPasteboardTypeString) };
    let ns_string = data?;
    let text = ns_string.to_string();
    if text.is_empty() {
        return None;
    }
    let kind = classify_text(&text);
    Some(CapturedItem {
        sequence,
        kind,
        bytes: text.into_bytes(),
        source_app: frontmost_app_name(),
        skip_reason: None,
    })
}

pub fn write_text_to_clipboard(text: &str) -> Result<u32, String> {
    let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
    unsafe {
        pasteboard.clearContents();
        let s = NSString::from_str(text);
        pasteboard.setString_forType(&s, NSPasteboardTypeString);
    }
    Ok(unsafe { pasteboard.changeCount() } as u32)
}

fn frontmost_app_name() -> Option<String> {
    use std::process::Command;
    Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg("tell application \"System Events\" to get name of first application process whose frontmost is true")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::classify_text;
    use crate::clipboard::types::EntryKind;

    #[test]
    fn classify_url_and_hex() {
        assert!(matches!(
            classify_text("https://example.com/x"),
            EntryKind::Url
        ));
        assert!(matches!(classify_text("#5865D9"), EntryKind::HexColor));
    }
}
