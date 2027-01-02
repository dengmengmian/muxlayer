//! Minimal macOS platform helpers for Cleanup Center.
//!
//! Directory picker: main-thread `NSOpenPanel` (directory only, single pick)
//! using existing objc2 bindings — no new plugin permissions, no network.
//! Icon encoding uses one bounded objc2 call (see `app_icon_data_url`).
//! Reveal: `/usr/bin/open -R` without a shell.

use crate::errors::AppError;

#[cfg(target_os = "macos")]
pub async fn pick_folder(app: &tauri::AppHandle) -> Result<Option<String>, AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<Option<String>, String>>();
    app.run_on_main_thread(move || {
        let result = pick_folder_on_main_thread();
        let _ = tx.send(result);
    })
    .map_err(|e| AppError::internal(format!("无法打开目录选择器：{e}")))?;
    match rx.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(AppError::new("INVALID_INPUT", message)),
        Err(_) => Err(AppError::internal("目录选择器未返回结果")),
    }
}

#[cfg(target_os = "macos")]
fn pick_folder_on_main_thread() -> Result<Option<String>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    let mtm = MainThreadMarker::new().ok_or_else(|| "请在主线程选择目录".to_string())?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setTreatsFilePackagesAsDirectories(false);
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    let path = panel
        .URL()
        .and_then(|url| url.path())
        .map(|path| path.to_string());
    Ok(path)
}

#[cfg(not(target_os = "macos"))]
pub async fn pick_folder(_app: &tauri::AppHandle) -> Result<Option<String>, AppError> {
    Err(AppError::new(
        "INVALID_INPUT",
        "当前平台尚未实现原生目录选择器，请在设置中使用路径文本添加",
    ))
}

#[cfg(target_os = "macos")]
pub fn reveal_in_finder(path: &std::path::Path) -> Result<(), AppError> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()
        .map_err(|e| AppError::internal(format!("无法打开访达：{e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::internal("访达未能定位该路径"))
    }
}

#[cfg(not(target_os = "macos"))]
pub fn reveal_in_finder(_path: &std::path::Path) -> Result<(), AppError> {
    Err(AppError::new("INVALID_INPUT", "当前平台尚未实现访达定位"))
}

// ---------------------------------------------------------------------------
// R3–R6 platform helpers (all read-only or user-visible navigation; none
// require administrator privileges and none invoke privileged tools such as
// `sfltool`).
// ---------------------------------------------------------------------------

use muxlayer_cleanup::app::RunningApp;

/// Running GUI applications via NSWorkspace (no elevation, no prompts).
/// Returns (apps, known). `known=false` means the platform query failed and
/// callers must treat running state as unknown (never default-select).
#[cfg(target_os = "macos")]
pub fn running_apps() -> (Vec<RunningApp>, bool) {
    use objc2_app_kit::NSWorkspace;
    objc2::rc::autoreleasepool(|_| {
        let ws = NSWorkspace::sharedWorkspace();
        let list = ws.runningApplications();
        let mut out = Vec::new();
        let mut known = true;
        for app in list.iter() {
            let bundle_id = app.bundleIdentifier().map(|s| s.to_string());
            let path = app
                .bundleURL()
                .and_then(|url| url.path())
                .map(|p| p.to_string());
            if bundle_id.is_none() && path.is_none() {
                known = false;
            }
            out.push(RunningApp { bundle_id, path });
        }
        (out, known)
    })
}

#[cfg(not(target_os = "macos"))]
pub fn running_apps() -> (Vec<RunningApp>, bool) {
    (Vec::new(), false)
}

/// Last-used timestamp via Spotlight metadata (`mdls`). Optional metadata
/// only: failures return None and are shown as unknown, never fabricated.
pub fn mdls_last_used(path: &std::path::Path) -> Option<i64> {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;
    static CACHE: OnceLock<Mutex<HashMap<(String, i64), (i64, std::time::Instant)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mtime = std::fs::symlink_metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let key = (path.to_string_lossy().into_owned(), mtime);
    if let Ok(g) = cache.lock() {
        if let Some((v, at)) = g.get(&key) {
            // Short TTL: launching an app does not change the bundle mtime,
            // so "recently used" must not stay stale for the whole session.
            if at.elapsed().as_secs() < 5 {
                return Some(*v);
            }
        }
    }
    let result = (|| -> Option<i64> {
        let args: Vec<OsString> = vec![
            "-name".into(),
            "kMDItemLastUsedDate".into(),
            "-raw".into(),
            path.as_os_str().to_os_string(),
        ];
        let env = vec![
            (
                OsString::from("PATH"),
                OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"),
            ),
            (OsString::from("LC_ALL"), OsString::from("C")),
        ];
        let out = muxlayer_cleanup::proc::with_reason("mdls_last_used", || {
            muxlayer_cleanup::proc::run_command(
                std::ffi::OsStr::new("/usr/bin/mdls"),
                &args,
                None,
                &env,
                Duration::from_millis(1500),
                4096,
            )
        });
        if out.spawn_error.is_some() || !out.ok() {
            return None;
        }
        let raw = out.stdout_lossy();
        let t = raw.trim();
        if t.is_empty() || t == "(null)" {
            return None;
        }
        // Format: "2026-12-21 06:34:23 +0000"
        let parsed = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S %z").ok()?;
        Some(parsed.and_utc().timestamp_millis())
    })();
    if let Some(ts) = result {
        if let Ok(mut g) = cache.lock() {
            if g.len() >= 512 {
                g.retain(|_, (_, at)| at.elapsed().as_secs() < 5);
                if g.len() >= 512 {
                    g.clear();
                }
            }
            g.insert(key, (ts, std::time::Instant::now()));
        }
    }
    result
}

/// Installed package receipts (used only for install-source identification;
/// deletion of receipts is never attempted — that would require admin).
pub fn pkg_receipts() -> Vec<String> {
    use std::ffi::OsString;
    use std::time::Duration;
    let env = vec![
        (
            OsString::from("PATH"),
            OsString::from("/usr/sbin:/usr/bin:/sbin:/bin"),
        ),
        (OsString::from("LC_ALL"), OsString::from("C")),
    ];
    let out = muxlayer_cleanup::proc::with_reason("pkgutil_receipts", || {
        muxlayer_cleanup::proc::run_command(
            std::ffi::OsStr::new("/usr/sbin/pkgutil"),
            &[OsString::from("--pkgs")],
            None,
            &env,
            Duration::from_millis(2500),
            512 * 1024,
        )
    });
    if out.spawn_error.is_some() || !out.ok() {
        return Vec::new();
    }
    out.stdout_lossy()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .take(4000)
        .collect()
}

/// Homebrew Caskroom directories to check (existence only; never executed).
pub fn caskroom_dirs() -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for d in ["/opt/homebrew/Caskroom", "/usr/local/Caskroom"] {
        let p = std::path::PathBuf::from(d);
        if p.is_dir() {
            out.push(p);
        }
    }
    out
}

/// Current user uid (for launchctl gui domain).
pub fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        rustix_uid()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

#[cfg(unix)]
fn rustix_uid() -> u32 {
    // Cached real uid of the process; avoids spawning `id -u` on every
    // overview/status poll.
    use std::sync::OnceLock;
    static UID: OnceLock<u32> = OnceLock::new();
    *UID.get_or_init(|| unsafe { libc::getuid() })
}

/// `launchctl list` for the current user's GUI domain (read-only, no prompt).
pub fn launchctl_list_gui() -> (std::collections::HashMap<String, Option<i64>>, bool) {
    use std::ffi::OsString;
    use std::time::Duration;
    let out = muxlayer_cleanup::proc::with_reason("launchctl_list_gui", || {
        muxlayer_cleanup::proc::run_command(
            std::ffi::OsStr::new("/bin/launchctl"),
            &[OsString::from("list")],
            None,
            &[
                (
                    OsString::from("PATH"),
                    OsString::from("/bin:/usr/bin:/usr/sbin:/sbin"),
                ),
                (OsString::from("LC_ALL"), OsString::from("C")),
            ],
            Duration::from_millis(2500),
            2 * 1024 * 1024,
        )
    });
    if out.spawn_error.is_some() || !out.ok() {
        return (std::collections::HashMap::new(), false);
    }
    (
        muxlayer_cleanup::startup::parse_launchctl_list(&out.stdout_lossy()),
        true,
    )
}

/// Probe one system-domain daemon label via `launchctl print system/<label>`.
/// Returns Some(pid option) when launchd answered, None when unknown.
pub fn launchctl_print_system(label: &str) -> Option<Option<i64>> {
    use std::ffi::OsString;
    use std::time::Duration;
    if label.is_empty() || label.contains('/') || label.len() > 200 {
        return None;
    }
    let out = muxlayer_cleanup::proc::with_reason("launchctl_print_system", || {
        muxlayer_cleanup::proc::run_command(
            std::ffi::OsStr::new("/bin/launchctl"),
            &[
                OsString::from("print"),
                OsString::from(format!("system/{label}")),
            ],
            None,
            &[
                (
                    OsString::from("PATH"),
                    OsString::from("/bin:/usr/bin:/usr/sbin:/sbin"),
                ),
                (OsString::from("LC_ALL"), OsString::from("C")),
            ],
            Duration::from_millis(1200),
            64 * 1024,
        )
    });
    if out.spawn_error.is_some() || !out.ok() {
        return None;
    }
    let text = out.stdout_lossy();
    let (_state, pid) = muxlayer_cleanup::startup::parse_launchctl_print(&text)?;
    Some(pid)
}

/// Open a file or folder with its default application (user-visible action).
pub fn open_path(path: &std::path::Path) -> Result<(), AppError> {
    if !path.is_absolute() {
        return Err(AppError::new("INVALID_INPUT", "路径必须是绝对路径"));
    }
    let status = std::process::Command::new("/usr/bin/open")
        .arg(path)
        .status()
        .map_err(|e| AppError::internal(format!("无法打开：{e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::internal("系统未能打开该路径"))
    }
}

/// Open macOS System Settings › General › Login Items & Extensions.
pub fn open_login_items_settings(uid: u32) -> Result<(), AppError> {
    let url = muxlayer_cleanup::startup::login_items_settings_url(uid);
    let status = std::process::Command::new("/usr/bin/open")
        .arg(&url)
        .status()
        .map_err(|e| AppError::internal(format!("无法打开系统设置：{e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::internal("系统未能打开登录项设置"))
    }
}

/// QuickLook preview (read-only, user-initiated).
pub fn quicklook_preview(path: &std::path::Path) -> Result<(), AppError> {
    if !path.is_absolute() {
        return Err(AppError::new("INVALID_INPUT", "路径必须是绝对路径"));
    }
    let status = std::process::Command::new("/usr/bin/qlmanage")
        .arg("-p")
        .arg(path)
        .status()
        .map_err(|e| AppError::internal(format!("无法打开快速预览：{e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::internal("系统未能打开快速预览"))
    }
}

/// Application icon as a PNG data URL (best-effort; None falls back to a
/// letter placeholder in the UI). No file contents are uploaded anywhere.
#[cfg(target_os = "macos")]
pub fn app_icon_data_url(path: &std::path::Path) -> Option<String> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    // R7: bounded LRU-ish icon cache keyed by path + mtime + size. The main
    // process RSS peak historically came from uncached full-size icon decoding
    // (NSImage 1024px TIFF ~70MB per icon without an autorelease pool).
    static CACHE: OnceLock<Mutex<HashMap<(String, i64, u64), Option<String>>>> = OnceLock::new();
    static ICON_LOCK: Mutex<()> = Mutex::new(());
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let meta = std::fs::symlink_metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let key = (path.to_string_lossy().into_owned(), mtime_ns, meta.len());
    if let Ok(g) = cache.lock() {
        if let Some(v) = g.get(&key) {
            return v.clone();
        }
    }
    // Serialize decoding to cap concurrent AppKit/CoreGraphics memory.
    let _serial = ICON_LOCK.lock().ok();
    let result = objc2::rc::autoreleasepool(|_| {
        let ws = NSWorkspace::sharedWorkspace();
        let ns_path = NSString::from_str(&key.0);
        let icon = ws.iconForFile(&ns_path);
        // Rendered at 88pt so a 44 CSS px inspector on Retina stays sharp; the
        // list uses 36 CSS px. Never decode/PNG-encode the full 1024px icon.
        let mut rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(88., 88.));
        // SAFETY: AppKit receives a live, writable rectangle and no hint dictionary.
        let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
        // SAFETY: An empty dictionary uses the default PNG encoding options.
        let png = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }?;
        let bytes = png.to_vec();
        if bytes.is_empty() || bytes.len() > 512 * 1024 {
            return None;
        }
        use base64::Engine;
        Some(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    });
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 256 {
            g.clear();
        }
        g.insert(key, result.clone());
    }
    result
}

#[cfg(not(target_os = "macos"))]
pub fn app_icon_data_url(_path: &std::path::Path) -> Option<String> {
    None
}

/// System OS version string for diagnostics (read-only `sw_vers`).
pub fn os_version() -> Option<String> {
    use std::sync::OnceLock;
    static VERSION: OnceLock<Option<String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            use std::ffi::OsString;
            use std::time::Duration;
            let out = muxlayer_cleanup::proc::with_reason("os_version", || {
                muxlayer_cleanup::proc::run_command(
                    std::ffi::OsStr::new("/usr/bin/sw_vers"),
                    &[OsString::from("-productVersion")],
                    None,
                    &[
                        (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
                        (OsString::from("LC_ALL"), OsString::from("C")),
                    ],
                    Duration::from_millis(1000),
                    128,
                )
            });
            if out.spawn_error.is_some() || !out.ok() {
                return None;
            }
            let v = out.stdout_lossy().trim().to_string();
            if v.is_empty() {
                None
            } else {
                Some(v)
            }
        })
        .clone()
}

/// Open macOS Privacy & Security → Full Disk Access (user-initiated navigation
/// only; never modifies TCC or any system setting).
#[cfg(target_os = "macos")]
pub fn open_full_disk_access_settings() -> Result<bool, AppError> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .status()
        .map_err(|e| AppError::internal(format!("无法打开系统设置：{e}")))?;
    Ok(status.success())
}

#[cfg(not(target_os = "macos"))]
pub fn open_full_disk_access_settings() -> Result<bool, AppError> {
    Err(AppError::new(
        "INVALID_INPUT",
        "当前平台不支持完全磁盘访问权限设置",
    ))
}
