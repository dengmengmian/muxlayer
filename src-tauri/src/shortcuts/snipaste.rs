use tauri_plugin_global_shortcut::{Modifiers, Shortcut};

// Qt swaps Meta and Control on macOS. A running process by itself is not a match.
fn qt_key(key: Shortcut, mac: bool) -> Option<u32> {
    let code = key.key.to_string();
    let main = match code.as_str() {
        "Space" => 32,
        "ArrowLeft" => 0x01000012,
        "ArrowUp" => 0x01000013,
        "ArrowRight" => 0x01000014,
        "ArrowDown" => 0x01000015,
        "Tab" => 0x01000001,
        "Enter" => 0x01000004,
        "Backspace" => 0x01000003,
        "Delete" => 0x01000007,
        "Home" => 0x01000010,
        "End" => 0x01000011,
        "PageUp" => 0x01000016,
        "PageDown" => 0x01000017,
        s if s.starts_with("Key") && s.len() == 4 => s.as_bytes()[3] as u32,
        s if s.starts_with("Digit") && s.len() == 6 => s.as_bytes()[5] as u32,
        s if s.starts_with('F') => 0x0100002f + s[1..].parse::<u32>().ok()?,
        _ => return None,
    };
    let ctrl = key.mods.contains(Modifiers::CONTROL);
    let meta = key.mods.intersects(Modifiers::SUPER | Modifiers::META);
    Some(
        main | (u32::from(key.mods.contains(Modifiers::SHIFT)) << 25)
            | (u32::from(if mac { meta } else { ctrl }) << 26)
            | (u32::from(key.mods.contains(Modifiers::ALT)) << 27)
            | (u32::from(if mac { ctrl } else { meta }) << 28),
    )
}

fn contains_binding(text: &str, target: u32) -> bool {
    let mut hotkeys = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            hotkeys = line == "[Hotkey]";
            continue;
        }
        if !hotkeys || line.starts_with([';', '#']) {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        if value
            .trim()
            .trim_matches('"')
            .split(',')
            .any(|v| v.trim().parse::<u32>() == Ok(target))
        {
            return true;
        }
    }
    false
}

fn configured(path: &std::path::Path, key: Shortcut) -> Result<bool, String> {
    use std::io::Read;
    let Some(target) = qt_key(key, cfg!(target_os = "macos")) else {
        return Ok(false);
    };
    match std::fs::symlink_metadata(path) {
        Ok(info) if info.is_file() && info.len() <= 262144 => {}
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("无法检查快捷键配置（{e}）")),
    };
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(262145).read_to_string(&mut text))
        .map_err(|e| format!("无法读取快捷键配置（{e}）"))?;
    Ok(text.len() <= 262144 && contains_binding(&text, target))
}

#[cfg(target_os = "macos")]
pub(super) async fn matches(key: Shortcut) -> Result<bool, String> {
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;
    if NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        "com.Snipaste",
    ))
    .count()
        != 1
    {
        return Ok(false);
    }
    let config = crate::fsutil::home_dir()
        .map_err(|e| e.message)?
        .join(".snipaste/config.ini");
    configured(&config, key)
}

#[cfg(windows)]
pub(super) async fn matches(key: Shortcut) -> Result<bool, String> {
    use std::time::Duration;
    use tokio::process::Command;
    use windows_sys::Win32::System::{
        SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
    };
    let mut dir = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if len == 0 || len >= dir.len() {
        return Err("无法定位 Windows 系统目录".into());
    }
    let powershell = std::path::PathBuf::from(String::from_utf16_lossy(&dir[..len]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    // Read the configuration only for one running desktop instance in this session.
    let script = r#"
        $ErrorActionPreference = 'Stop'
        $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
        $apps = @([Diagnostics.Process]::GetProcessesByName('Snipaste') | Where-Object { $_.SessionId -eq $session })
        if ($apps.Count -ne 1) { exit 2 }
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        [Console]::Write($apps[0].MainModule.FileName)
        exit 0
    "#;
    let mut command = Command::new(powershell);
    command
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(8), command.output())
        .await
        .map_err(|_| "检测快捷键配置超时")?
        .map_err(|e| e.to_string())?;
    if output.status.code() == Some(2) {
        return Ok(false);
    }
    if !output.status.success() {
        return Err("无法检查运行中的应用".into());
    }
    let path =
        std::path::PathBuf::from(String::from_utf8(output.stdout).map_err(|_| "应用路径无效")?);
    let Some(dir) = path.parent().filter(|p| p.is_absolute()) else {
        return Ok(false);
    };
    configured(&dir.join("config.ini"), key)
}

#[test]
fn requires_exact_configured_key_and_platform_modifiers() {
    let mac = qt_key("Command+Shift+A".parse().unwrap(), true).unwrap();
    let win = qt_key("Control+Shift+A".parse().unwrap(), false).unwrap();
    assert_eq!(mac, 100663361);
    assert_eq!(win, mac);
    let settings = "[Hotkey]\nsnip=\"100663361, 100663296\"";
    assert!(contains_binding(settings, mac));
    assert!(!contains_binding(
        settings,
        qt_key("Control+Shift+A".parse().unwrap(), true).unwrap()
    ));
    assert!(!contains_binding(
        settings,
        qt_key("Command+Shift+Space".parse().unwrap(), true).unwrap()
    ));
    assert!(!contains_binding("[General]\nsnip=100663361", mac));
    assert!(!contains_binding("[Hotkey]\n;snip=100663361", mac));
}
