use super::{classify_text, CapturedItem, PasteTarget};
use crate::clipboard::{images, EntryKind};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

fn clipboard_owner_name() -> Option<String> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            DataExchange::GetClipboardOwner,
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };
    // Query only the clipboard owner, never infer it from the active window.
    unsafe {
        let owner = GetClipboardOwner();
        if owner.is_null() {
            return None;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(owner, &mut pid) == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        std::path::Path::new(&String::from_utf16_lossy(&buf[..len as usize]))
            .file_name()?
            .to_str()
            .map(str::to_owned)
    }
}

pub fn pick_application(
    owner: windows_sys::Win32::Foundation::HWND,
) -> Result<Option<String>, String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
        OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<u16> = "应用程序 (*.exe)\0*.exe\0\0".encode_utf16().collect();
    let mut data = vec![0u16; 32768];
    let mut dlg = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: data.as_mut_ptr(),
        nMaxFile: data.len() as u32,
        Flags: OFN_FILEMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_EXPLORER
            | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dlg) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        if code == 0 {
            return Ok(None);
        }
        return Err(format!("无法选择应用 ({code})"));
    }
    let name = &data[dlg.nFileOffset as usize..];
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Ok(Some(String::from_utf16_lossy(&name[..end])))
}

pub fn clipboard_supported() -> bool {
    true
}
pub fn read_change_count() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn read_clipboard(_transient: bool, _concealed: bool) -> Option<CapturedItem> {
    let sequence = read_change_count();
    let source_app = clipboard_owner_name();
    let mut cb = arboard::Clipboard::new().ok()?;
    let (kind, bytes) = if let Ok(files) = cb.get().file_list() {
        (
            EntryKind::FilePaths,
            files
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n")
                .into_bytes(),
        )
    } else if let Ok(image) = cb.get_image() {
        if image.bytes.len() > 96 * 1024 * 1024 {
            return None;
        }
        let rgba = image::RgbaImage::from_raw(
            image.width as u32,
            image.height as u32,
            image.bytes.into_owned(),
        )?;
        (
            EntryKind::Image,
            images::png(&image::DynamicImage::ImageRgba8(rgba)).ok()?,
        )
    } else {
        let text = cb.get_text().ok()?;
        match cb.get().html() {
            Ok(html) if html.len() + text.len() + 5 <= 512 * 1024 => (
                EntryKind::RichText,
                super::rich_payload(&text, 2, html.as_bytes()),
            ),
            _ => (classify_text(&text), text.into_bytes()),
        }
    };
    Some(CapturedItem {
        sequence,
        kind,
        bytes,
        source_app,
        source_file: None,
        skip_reason: None,
    })
}
pub fn write_text_to_clipboard(text: &str) -> Result<u32, String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text))
        .map_err(|e| e.to_string())?;
    Ok(read_change_count())
}
pub fn write_image(bytes: &[u8]) -> Result<u32, String> {
    let img = images::decode(bytes).map_err(|e| e.message)?.into_rgba8();
    let data = arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: img.into_raw().into(),
    };
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_image(data))
        .map_err(|e| e.to_string())?;
    Ok(read_change_count())
}

pub fn capture_paste_target() -> Option<PasteTarget> {
    let hwnd = unsafe { GetForegroundWindow() } as isize;
    if hwnd == 0 {
        return None;
    }
    Some(PasteTarget {
        label: format!("hwnd:{hwnd}"),
        hwnd,
    })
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

pub fn dispatch_paste_to_target(target: &PasteTarget, sequence: u32) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

    unsafe {
        if SetForegroundWindow(target.hwnd as _) == 0 {
            return Err("无法激活粘贴目标窗口".into());
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    if unsafe { GetForegroundWindow() } as isize != target.hwnd || read_change_count() != sequence {
        return Err("目标或剪贴板已变化".into());
    }
    let down = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            ki: windows_sys::Win32::UI::Input::KeyboardAndMouse::KEYBDINPUT {
                wVk: 0x11, // VK_CONTROL
                wScan: 0,
                dwFlags: 0,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let v_down = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            ki: windows_sys::Win32::UI::Input::KeyboardAndMouse::KEYBDINPUT {
                wVk: 0x56,
                wScan: 0,
                dwFlags: 0,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let v_up = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            ki: windows_sys::Win32::UI::Input::KeyboardAndMouse::KEYBDINPUT {
                wVk: 0x56,
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let ctrl_up = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            ki: windows_sys::Win32::UI::Input::KeyboardAndMouse::KEYBDINPUT {
                wVk: 0x11,
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let batch = [down, v_down, v_up, ctrl_up];
    unsafe {
        let sent = SendInput(
            batch.len() as u32,
            batch.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
        if sent != batch.len() as u32 {
            return Err("SendInput 粘贴失败".into());
        }
    }
    Ok(())
}

pub fn write_rich(text: &str, _format: u8, raw: &[u8]) -> Result<u32, String> {
    let html = std::str::from_utf8(raw).map_err(|e| e.to_string())?;
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_html(html, Some(text)))
        .map_err(|e| e.to_string())?;
    Ok(read_change_count())
}
