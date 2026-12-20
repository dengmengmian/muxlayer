#![allow(unused_unsafe)]

use crate::clipboard::images;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeHTML, NSPasteboardTypePNG,
    NSPasteboardTypeRTF, NSPasteboardTypeString, NSPasteboardTypeTIFF, NSRunningApplication,
    NSWorkspace,
};
use objc2_foundation::{NSData, NSString};

use super::{classify_text, CapturedItem, PasteTarget};
use crate::clipboard::types::EntryKind;

// Settings stores application names, never resolve a user-supplied file path.
#[allow(deprecated)]
pub fn application_icon(name: &str) -> Option<String> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};

    if name.is_empty() || name.len() > 255 || name.contains(['/', ':', '\0']) {
        return None;
    }
    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let path = workspace.fullPathForApplication(&NSString::from_str(name))?;
        let icon = workspace.iconForFile(&path);
        let mut rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(48., 48.));
        // SAFETY: AppKit receives a live, writable rectangle and no hint dictionary.
        let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
        // SAFETY: An empty dictionary uses the default PNG encoding options.
        let png = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }?;
        let bytes = png.to_vec();
        if rep.pixelsWide() > 64 || rep.pixelsHigh() > 64 {
            let small = images::decode(&bytes).ok()?.thumbnail(48, 48);
            return Some(images::data_url(&images::png(&small).ok()?));
        }
        Some(images::data_url(&bytes))
    })
}

pub fn clipboard_supported() -> bool {
    true
}

pub fn read_change_count() -> u32 {
    unsafe { NSPasteboard::generalPasteboard().changeCount() as u32 }
}

pub fn read_clipboard(ignore_transient: bool, ignore_concealed: bool) -> Option<CapturedItem> {
    objc2::rc::autoreleasepool(|_| {
        read_from(
            &NSPasteboard::generalPasteboard(),
            ignore_transient,
            ignore_concealed,
        )
    })
}

fn read_from(
    pb: &NSPasteboard,
    ignore_transient: bool,
    ignore_concealed: bool,
) -> Option<CapturedItem> {
    let sequence = pb.changeCount() as u32;
    let types = pb.types()?;
    if (ignore_transient
        && types.containsObject(&NSString::from_str("org.nspasteboard.TransientType")))
        || (ignore_concealed
            && types.containsObject(&NSString::from_str("org.nspasteboard.ConcealedType")))
    {
        return None;
    }
    let (kind, bytes) = unsafe {
        if types.containsObject(NSPasteboardTypeFileURL) {
            let paths = pb
                .pasteboardItems()?
                .iter()
                .filter_map(|item| item.stringForType(NSPasteboardTypeFileURL))
                .filter_map(|v| tauri::Url::parse(&v.to_string()).ok()?.to_file_path().ok())
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            (EntryKind::FilePaths, paths.join("\n").into_bytes())
        } else if types.containsObject(NSPasteboardTypePNG)
            || types.containsObject(NSPasteboardTypeTIFF)
        {
            let png = pb.dataForType(NSPasteboardTypePNG);
            let raw = png
                .as_ref()
                .cloned()
                .or_else(|| pb.dataForType(NSPasteboardTypeTIFF))?;
            let bytes = if png.is_some() {
                if raw.len() > images::MAX_BYTES {
                    return None;
                }
                raw.to_vec()
            } else {
                if raw.len() > 96 * 1024 * 1024 {
                    return None;
                }
                let image = images::decode(&raw.to_vec()).ok()?;
                images::png(&image).ok()?
            };
            (EntryKind::Image, bytes)
        } else {
            let text = pb.stringForType(NSPasteboardTypeString)?.to_string();
            let rich = [(1, NSPasteboardTypeRTF), (2, NSPasteboardTypeHTML)]
                .into_iter()
                .find_map(|(format, ty)| {
                    if !types.containsObject(ty) {
                        return None;
                    }
                    let data = pb.dataForType(ty)?;
                    if data.len() + text.len() + 5 > 512 * 1024 {
                        return None;
                    }
                    Some(super::rich_payload(&text, format, &data.to_vec()))
                });
            match rich {
                Some(data) => (EntryKind::RichText, data),
                None => (classify_text(&text), text.into_bytes()),
            }
        }
    };
    if bytes.is_empty() || pb.changeCount() as u32 != sequence {
        return None;
    }
    let app = NSWorkspace::sharedWorkspace().frontmostApplication();
    Some(CapturedItem {
        sequence,
        kind,
        bytes,
        source_app: app
            .as_ref()
            .and_then(|a| a.localizedName())
            .map(|s| s.to_string()),
        source_file: app
            .and_then(|a| a.bundleURL())
            .and_then(|u| u.lastPathComponent())
            .map(|s| s.to_string()),
        skip_reason: None,
    })
}

pub fn write_text_to_clipboard(text: &str) -> Result<u32, String> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    if !pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString }) {
        return Err("无法写入文本".into());
    }
    Ok(pb.changeCount() as u32)
}

pub fn write_rich(text: &str, format: u8, raw: &[u8]) -> Result<u32, String> {
    let pb = NSPasteboard::generalPasteboard();
    write_rich_to(&pb, text, format, raw)
}
fn write_rich_to(pb: &NSPasteboard, text: &str, format: u8, raw: &[u8]) -> Result<u32, String> {
    let ty = unsafe {
        match format {
            1 => NSPasteboardTypeRTF,
            2 => NSPasteboardTypeHTML,
            _ => return Err("未知文本格式".into()),
        }
    };
    pb.clearContents();
    if !pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
        || !pb.setData_forType(Some(&NSData::with_bytes(raw)), ty)
    {
        return Err("无法写入富文本".into());
    }
    Ok(pb.changeCount() as u32)
}
pub fn write_image(bytes: &[u8]) -> Result<u32, String> {
    let pb = NSPasteboard::generalPasteboard();
    write_image_to(&pb, bytes)
}

fn write_image_to(pb: &NSPasteboard, bytes: &[u8]) -> Result<u32, String> {
    let data = NSData::with_bytes(bytes);
    pb.clearContents();
    if !pb.setData_forType(Some(&data), unsafe { NSPasteboardTypePNG }) {
        return Err("无法写入图片".into());
    }
    Ok(pb.changeCount() as u32)
}

pub fn capture_paste_target() -> Option<PasteTarget> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid <= 0 || pid as u32 == std::process::id() {
        return None;
    }
    Some(PasteTarget {
        label: app.localizedName()?.to_string(),
        pid,
    })
}

pub fn dispatch_paste_to_target(target: &PasteTarget, sequence: u32) -> Result<(), String> {
    use std::ffi::c_void;
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPostToPid(pid: i32, event: *mut c_void);
    }
    if !accessibility_trusted() {
        return Err("请允许辅助功能权限".into());
    }
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)
        .ok_or("原应用已退出")?;
    if app.localizedName().map(|s| s.to_string()).as_ref() != Some(&target.label) {
        return Err("目标已改变".into());
    }
    let front = || {
        NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map(|a| a.processIdentifier())
    };
    if front() == Some(std::process::id() as i32)
        && !app.activateWithOptions(objc2_app_kit::NSApplicationActivationOptions::empty())
    {
        return Err("无法切回原应用".into());
    }
    for _ in 0..15 {
        if front() != Some(std::process::id() as i32) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    if front() != Some(target.pid) || read_change_count() != sequence {
        return Err("目标或剪贴板已变化".into());
    }
    // Command-V is dispatched only to the original process.
    unsafe {
        for down in [true, false] {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), 9, down);
            if event.is_null() {
                return Err("无法创建粘贴事件".into());
            }
            CGEventSetFlags(event, 1 << 20);
            CGEventPostToPid(target.pid, event);
            core_foundation::base::CFRelease(event);
        }
    }
    Ok(())
}

pub fn accessibility_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    unsafe { AXIsProcessTrusted() }
}

pub fn paste_dispatch_status() -> (bool, Option<String>) {
    if accessibility_trusted() {
        return (true, None);
    }
    let mut hint = "当前运行的 MuxLayer 未获辅助功能权限。仍可复制后按 ⌘V 粘贴。".to_string();
    if let Ok(exe) = std::env::current_exe() {
        let app = exe
            .ancestors()
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .unwrap_or(&exe);
        hint.push_str(&format!("\n请在系统设置中核对 {}", app.display()));
    }
    (false, Some(hint))
}

/// 弹出 macOS 系统「是否允许控制此电脑」对话框（用户须确认）。
pub fn request_paste_accessibility_prompt() -> bool {
    if accessibility_trusted() {
        return true;
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
    }
    use core_foundation::base::TCFType;
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::CFString;

    let key = CFString::new("AXTrustedCheckOptionPrompt");
    let val = CFBoolean::true_value();
    let opts = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), val.as_CFType())]);
    unsafe {
        AXIsProcessTrustedWithOptions(opts.as_concrete_TypeRef() as *const _);
    }
    accessibility_trusted()
}

pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

/// 面板打开时仅由前端弹窗引导；此处不再静默跳设置。
pub fn prompt_accessibility_if_needed() {}

pub fn pick_application() -> Result<Option<String>, String> {
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSArray, NSURL};
    let mtm = objc2::MainThreadMarker::new().ok_or("请在主线程选择应用")?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setCanChooseFiles(true);
    panel.setAllowsMultipleSelection(false);
    panel.setTreatsFilePackagesAsDirectories(false);
    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
        "/Applications",
    ))));
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[NSString::from_str(
        "app",
    )])));
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    panel
        .URL()
        .and_then(|url| url.lastPathComponent())
        .map(|s| Some(s.to_string()))
        .ok_or_else(|| "无法读取应用名称".into())
}

#[cfg(test)]
mod tests {
    use super::classify_text;
    use crate::clipboard::types::EntryKind;

    #[test]
    #[ignore = "requires an installed ChatGPT.app and a macOS desktop session"]
    fn source_icon_from_installed_application() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let start = std::time::Instant::now();
        let icon = super::application_icon("ChatGPT").unwrap();
        let elapsed = start.elapsed();
        let png = STANDARD
            .decode(icon.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let image = super::images::decode(&png).unwrap();
        eprintln!(
            "ChatGPT icon: {}x{}, {} bytes, {:?}",
            image.width(),
            image.height(),
            png.len(),
            elapsed
        );
        assert!(image.width() >= 24 && image.height() >= 24);
        assert!(image.width() <= 64 && image.height() <= 64);
        let warm = std::time::Instant::now();
        for _ in 0..10 {
            assert!(super::application_icon("ChatGPT").is_some());
        }
        eprintln!("10 warm lookups: {:?}", warm.elapsed());
        assert!(super::application_icon("/Applications/ChatGPT.app").is_none());
    }

    #[test]
    fn classify_url_and_hex() {
        assert!(matches!(
            classify_text("https://example.com/x"),
            EntryKind::Url
        ));
        assert!(matches!(classify_text("#5865D9"), EntryKind::HexColor));
    }

    #[test]
    fn private_board_prefers_screenshot_and_respects_concealed() {
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString};
        use objc2_foundation::{NSData, NSString};
        let pb = NSPasteboard::pasteboardWithUniqueName();
        let bytes=hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
        unsafe {
            assert!(pb.setString_forType(&NSString::from_str("fallback"), NSPasteboardTypeString));
            assert!(pb.setData_forType(Some(&NSData::with_bytes(&bytes)), NSPasteboardTypePNG));
        }
        let item = super::read_from(&pb, true, false).unwrap();
        assert_eq!(item.kind, EntryKind::Image);
        assert_eq!(item.bytes, bytes);
        pb.setString_forType(
            &NSString::from_str(""),
            &NSString::from_str("org.nspasteboard.ConcealedType"),
        );
        assert!(super::read_from(&pb, true, true).is_none());
        super::write_image_to(&pb, &bytes).unwrap();
        assert_eq!(super::read_from(&pb, true, true).unwrap().bytes, bytes);
        pb.clearContents();
    }

    #[test]
    fn rich_text_has_plain_fallback() {
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
        use objc2_foundation::{NSData, NSString};
        let pb = NSPasteboard::pasteboardWithUniqueName();
        unsafe {
            pb.setString_forType(&NSString::from_str("hello"), NSPasteboardTypeString);
            pb.setData_forType(
                Some(&NSData::with_bytes(b"<b>hello</b>")),
                NSPasteboardTypeHTML,
            );
        }
        let item = super::read_from(&pb, true, false).unwrap();
        assert_eq!(item.kind, EntryKind::RichText);
        let (text, format, raw) = super::super::rich_parts(&item.bytes).unwrap();
        assert_eq!(text, "hello");
        super::write_rich_to(&pb, text, format, raw).unwrap();
        assert_eq!(
            super::read_from(&pb, true, false).unwrap().bytes,
            item.bytes
        );
        pb.clearContents();
    }

    #[test]
    fn paste_hint_identifies_the_running_copy_when_untrusted() {
        let (available, hint) = super::paste_dispatch_status();
        if available {
            assert!(hint.is_none());
        } else {
            let exe = std::env::current_exe().unwrap();
            assert!(hint.unwrap().contains(&exe.display().to_string()));
        }
    }
}
