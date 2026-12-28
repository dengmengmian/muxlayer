use std::{
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
// ShellLinkHeader.HotKey describes the launch binding on a Start menu shortcut.
// It is configuration evidence only, not ownership of a RegisterHotKey handle.
pub fn configured_owners(key: tauri_plugin_global_shortcut::Shortcut) -> Vec<String> {
    use std::io::Read;
    use tauri_plugin_global_shortcut::Modifiers;
    // HeaderSize and the complete Shell Link CLSID, in little-endian order.
    const LINK_HEADER: [u8; 20] = [
        76, 0, 0, 0, 1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
    ];
    if key.mods.intersects(Modifiers::META | Modifiers::SUPER) {
        return vec![];
    }
    let code = key.key.to_string();
    let vk = match code.as_str() {
        "Space" => VK_SPACE as u8,
        s if s.starts_with("Key") && s.len() == 4 => s.as_bytes()[3],
        s if s.starts_with("Digit") && s.len() == 6 => s.as_bytes()[5],
        s if s.starts_with('F') => match s[1..].parse::<u8>() {
            Ok(n @ 1..=24) => VK_F1 as u8 + n - 1,
            _ => return vec![],
        },
        _ => return vec![],
    };
    let mods = u8::from(key.mods.contains(Modifiers::SHIFT))
        | u8::from(key.mods.contains(Modifiers::CONTROL)) << 1
        | u8::from(key.mods.contains(Modifiers::ALT)) << 2;
    let Some(root) = std::env::var_os("APPDATA") else {
        return vec![];
    };
    let mut dirs = vec![PathBuf::from(root).join(r"Microsoft\Windows\Start Menu\Programs")];
    let mut names = Vec::new();
    let mut count = 0;
    while let Some(dir) = dirs.pop() {
        let Ok(items) = std::fs::read_dir(dir) else {
            continue;
        };
        for item in items.flatten() {
            count += 1;
            if count > 1024 {
                return names;
            }
            let Ok(kind) = item.file_type() else { continue };
            let path = item.path();
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            if !kind.is_file()
                || !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            let mut header = [0u8; 76];
            if std::fs::File::open(&path)
                .and_then(|mut f| f.read_exact(&mut header))
                .is_ok()
                && header.starts_with(&LINK_HEADER)
                && header[64..66] == [vk, mods]
            {
                if let Some(name) = path.file_stem() {
                    names.push(name.to_string_lossy().into_owned());
                }
            }
        }
    }
    names
}

// WH_KEYBOARD_LL runs on the installing UI thread, before RegisterHotKey.
// Only consume a chord while the recorder's own window has the foreground.
struct Recorder {
    window: HWND,
    hook: HHOOK,
    channel: tauri::ipc::Channel<String>,
    held: Option<u16>,
}
thread_local! {
    static RECORDER: std::cell::RefCell<Option<Recorder>> = const { std::cell::RefCell::new(None) };
}

pub fn record(window: HWND, channel: tauri::ipc::Channel<String>) -> Result<bool, String> {
    end_recording()?;
    if unsafe { GetForegroundWindow() } != window || window.is_null() {
        return Err("请回到设置窗口录入快捷键".into());
    }
    let hook = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(record_chord),
            GetModuleHandleW(null()),
            0,
        )
    };
    if hook.is_null() {
        return Err(format!(
            "无法开启组合键录入（{}）",
            std::io::Error::last_os_error()
        ));
    }
    RECORDER.set(Some(Recorder {
        window,
        hook,
        channel,
        held: None,
    }));
    Ok(true)
}

pub fn end_recording() -> Result<(), String> {
    if let Some(recorder) = RECORDER.take() {
        if unsafe { UnhookWindowsHookEx(recorder.hook) } == 0 {
            return Err(format!(
                "无法结束组合键录入（{}）",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

unsafe extern "system" fn record_chord(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    let pass = || CallNextHookEx(null_mut(), code, msg, data);
    if code < 0 || data == 0 {
        return pass();
    }
    let foreground = GetForegroundWindow();
    let handled = RECORDER.with_borrow_mut(|slot| {
        let Some(recorder) = slot.as_mut().filter(|r| r.window == foreground) else {
            return false;
        };
        let event = &*(data as *const KBDLLHOOKSTRUCT);
        let vk = event.vkCode as u16;
        if recorder.held == Some(vk) {
            if event.flags & LLKHF_UP != 0 {
                recorder.held = None;
            }
            return true;
        }
        if event.flags & LLKHF_UP != 0 || vk == VK_ESCAPE {
            return false;
        }
        // Modifier presses are delivered normally. Only inspect modifiers
        // already held before the primary key went down.
        let down = |key: u16| GetAsyncKeyState(key.into()) < 0;
        let mut chord = String::new();
        if down(VK_CONTROL) {
            chord.push_str("Control+");
        }
        if down(VK_LWIN) || down(VK_RWIN) {
            chord.push_str("Command+");
        }
        if down(VK_MENU) {
            chord.push_str("Alt+");
        }
        if chord.is_empty() {
            return false;
        }
        let Some(key) = primary_key(vk, event.flags & LLKHF_EXTENDED != 0) else {
            return false;
        };
        if down(VK_SHIFT) {
            chord.push_str("Shift+");
        }
        chord.push_str(&key);
        recorder.held = Some(vk);
        if let Err(e) = recorder.channel.send(chord) {
            eprintln!("[shortcuts] recorder channel: {e}");
        }
        true
    });
    if handled {
        1
    } else {
        pass()
    }
}

fn primary_key(vk: u16, extended: bool) -> Option<String> {
    let name = match vk {
        VK_A..=VK_Z | VK_0..=VK_9 => return Some(char::from(vk as u8).to_string()),
        VK_F1..=VK_F24 => return Some(format!("F{}", vk - VK_F1 + 1)),
        VK_NUMPAD0..=VK_NUMPAD9 => return Some(format!("Numpad{}", vk - VK_NUMPAD0)),
        VK_SPACE => "Space",
        VK_RETURN if extended => "NumpadEnter",
        VK_RETURN => "Enter",
        VK_TAB => "Tab",
        VK_BACK => "Backspace",
        VK_DELETE => "Delete",
        VK_INSERT => "Insert",
        VK_HOME => "Home",
        VK_END => "End",
        VK_NEXT => "PageDown",
        VK_PRIOR => "PageUp",
        VK_LEFT => "ArrowLeft",
        VK_RIGHT => "ArrowRight",
        VK_UP => "ArrowUp",
        VK_DOWN => "ArrowDown",
        VK_OEM_COMMA => "Comma",
        VK_OEM_PERIOD => "Period",
        VK_OEM_MINUS => "Minus",
        VK_OEM_PLUS => "Equal",
        VK_OEM_1 => "Semicolon",
        VK_OEM_2 => "Slash",
        VK_OEM_3 => "Backquote",
        VK_OEM_4 => "BracketLeft",
        VK_OEM_5 => "Backslash",
        VK_OEM_6 => "BracketRight",
        VK_OEM_7 => "Quote",
        VK_ADD => "NumpadAdd",
        VK_SUBTRACT => "NumpadSubtract",
        VK_MULTIPLY => "NumpadMultiply",
        VK_DIVIDE => "NumpadDivide",
        VK_DECIMAL => "NumpadDecimal",
        VK_SNAPSHOT => "PrintScreen",
        VK_CAPITAL => "CapsLock",
        VK_NUMLOCK => "NumLock",
        VK_SCROLL => "ScrollLock",
        VK_PAUSE => "Pause",
        VK_VOLUME_MUTE => "AudioVolumeMute",
        VK_VOLUME_DOWN => "AudioVolumeDown",
        VK_VOLUME_UP => "AudioVolumeUp",
        VK_MEDIA_NEXT_TRACK => "MediaTrackNext",
        VK_MEDIA_PREV_TRACK => "MediaTrackPrevious",
        VK_MEDIA_PLAY_PAUSE => "MediaPlayPause",
        VK_MEDIA_STOP => "MediaStop",
        _ => return None,
    };
    Some(name.into())
}

// Resolve the virtual key once, never translate unrelated keystrokes in the hook.
pub(super) struct Priority {
    hook: HHOOK,
    vk: u16,
    numpad_enter: bool,
    modifiers: tauri_plugin_global_shortcut::Modifiers,
    held: std::cell::Cell<bool>,
}

impl Drop for Priority {
    fn drop(&mut self) {
        if unsafe { UnhookWindowsHookEx(self.hook) } == 0 {
            eprintln!("[shortcuts] unhook: {}", std::io::Error::last_os_error());
        }
    }
}

pub(super) fn reserved(key: super::Shortcut) -> bool {
    use tauri_plugin_global_shortcut::{Code, Modifiers};
    let alt = key.mods.contains(Modifiers::ALT);
    let ctrl = key.mods.contains(Modifiers::CONTROL);
    (alt && matches!(key.key, Code::Tab | Code::Escape | Code::F4))
        || (ctrl && key.key == Code::Escape)
        || (ctrl && alt && key.key == Code::Delete)
        || (key.mods.contains(Modifiers::SUPER) && key.key == Code::KeyL)
}

pub(super) fn priority(key: super::Shortcut, _target: super::Target) -> Result<Priority, String> {
    use tauri_plugin_global_shortcut::{Code, Modifiers};
    if reserved(key) || key.mods.intersects(Modifiers::SUPER | Modifiers::META) {
        return Err("此组合键由 Windows 保留，请换一个组合键".into());
    }
    let numpad_enter = key.key == Code::NumpadEnter;
    let name = key.key.to_string();
    let name = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))
        .unwrap_or(&name);
    let vk = (1..=254)
        .find(|vk| primary_key(*vk, numpad_enter).as_deref() == Some(name))
        .ok_or("Windows 不支持接管这个按键")?;
    let hook = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(priority_key),
            GetModuleHandleW(null()),
            0,
        )
    };
    if hook.is_null() {
        return Err(format!(
            "无法接管快捷键（{}）",
            std::io::Error::last_os_error()
        ));
    }
    Ok(Priority {
        hook,
        vk,
        numpad_enter,
        modifiers: key.mods,
        held: std::cell::Cell::new(false),
    })
}

unsafe extern "system" fn priority_key(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    use tauri_plugin_global_shortcut::Modifiers;
    let pass = || CallNextHookEx(null_mut(), code, msg, data);
    if code < 0 || data == 0 {
        return pass();
    }
    let event = &*(data as *const KBDLLHOOKSTRUCT);
    let consumed = super::ACTIVE.with_borrow(|current| {
        current.iter().any(|slot| {
            let Some(binding) = &slot.priority else {
                return false;
            };
            if u32::from(binding.vk) != event.vkCode
                || (binding.vk == VK_RETURN
                    && binding.numpad_enter != (event.flags & LLKHF_EXTENDED != 0))
            {
                return false;
            }
            if event.flags & LLKHF_UP != 0 {
                return binding.held.replace(false);
            }
            if RECORDER.with_borrow(|r| {
                r.as_ref()
                    .is_some_and(|r| r.window == GetForegroundWindow())
            }) {
                return false;
            }
            if binding.held.get() {
                return true;
            }
            let down = |key: u16| GetAsyncKeyState(key.into()) < 0;
            if down(VK_CONTROL) != binding.modifiers.contains(Modifiers::CONTROL)
                || down(VK_MENU) != binding.modifiers.contains(Modifiers::ALT)
                || down(VK_SHIFT) != binding.modifiers.contains(Modifiers::SHIFT)
                || down(VK_LWIN)
                || down(VK_RWIN)
            {
                return false;
            }
            binding.held.set(true);
            slot.target.dispatch(slot.app.clone());
            true
        })
    });
    if consumed {
        1
    } else {
        pass()
    }
}
