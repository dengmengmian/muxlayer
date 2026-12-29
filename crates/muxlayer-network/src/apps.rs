//! Application identity resolution.
//!
//! A persistent policy binds to a stable identity key, never to a temporary
//! PID: `bundle:<CFBundleIdentifier>`, `path:<executable>`, `name:<name>` or
//! `launch:<context>`. Resolution prefers the bundle id, then the canonical
//! executable path, then the process name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentityKind {
    Bundle,
    Path,
    Name,
    Launch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppIdentity {
    pub key: String,
    pub kind: IdentityKind,
    pub value: String,
    /// Human readable label (app name without `.app` when available).
    pub label: String,
}

impl AppIdentity {
    pub fn from_key(key: &str) -> Option<Self> {
        let (prefix, value) = key.split_once(':')?;
        let kind = match prefix {
            "bundle" => IdentityKind::Bundle,
            "path" => IdentityKind::Path,
            "name" => IdentityKind::Name,
            "launch" => IdentityKind::Launch,
            _ => return None,
        };
        let label = label_for(kind, value);
        Some(Self {
            key: key.to_owned(),
            kind,
            value: value.to_owned(),
            label,
        })
    }

    pub fn bundle(bundle_id: &str, label: impl Into<String>) -> Self {
        Self {
            key: format!("bundle:{bundle_id}"),
            kind: IdentityKind::Bundle,
            value: bundle_id.to_owned(),
            label: label.into(),
        }
    }

    pub fn path(path: &str) -> Self {
        let label = label_for(IdentityKind::Path, path);
        Self {
            key: format!("path:{path}"),
            kind: IdentityKind::Path,
            value: path.to_owned(),
            label,
        }
    }

    pub fn name(name: &str) -> Self {
        Self {
            key: format!("name:{name}"),
            kind: IdentityKind::Name,
            value: name.to_owned(),
            label: name.to_owned(),
        }
    }

    pub fn launch(context: &str) -> Self {
        Self {
            key: format!("launch:{context}"),
            kind: IdentityKind::Launch,
            value: context.to_owned(),
            label: context.to_owned(),
        }
    }
}

fn label_for(kind: IdentityKind, value: &str) -> String {
    match kind {
        IdentityKind::Bundle => value
            .rsplit('.')
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or(value)
            .to_owned(),
        IdentityKind::Path => Path::new(value)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| value.to_owned()),
        IdentityKind::Name | IdentityKind::Launch => value.to_owned(),
    }
}

/// Pure path check: find the **outermost** enclosing `.app` bundle of an
/// executable path. Helper processes often live in nested bundles such as
/// `ChatGPT.app/Contents/Resources/Spot.app/Contents/MacOS/Spot` or
/// `Google Chrome.app/Contents/Frameworks/.../Helper.app/...`; those helpers
/// belong to the top-level application, not to a separate app identity.
pub fn app_bundle_path(executable: &str) -> Option<PathBuf> {
    let path = Path::new(executable);
    let mut outermost: Option<&Path> = None;
    for ancestor in path.ancestors() {
        if ancestor
            .extension()
            .is_some_and(|extension| extension == "app")
        {
            outermost = Some(ancestor);
        }
    }
    outermost.map(Path::to_path_buf)
}

/// Cached reader of CFBundleIdentifier from an Info.plist. On macOS it asks
/// `plutil`; tests inject a fake resolver.
pub struct BundleIdCache {
    cache: Mutex<BTreeMap<String, Option<String>>>,
}

impl Default for BundleIdCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BundleIdCache {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn bundle_id_for_executable(&self, executable: &str) -> Option<String> {
        let bundle = app_bundle_path(executable)?;
        let key = bundle.to_string_lossy().into_owned();
        if let Some(cached) = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
        {
            return cached.clone();
        }
        let resolved = read_bundle_id(&bundle.join("Contents/Info.plist"));
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, resolved.clone());
        resolved
    }
}

/// Read CFBundleIdentifier from a plist. Pure parsing for XML plists keeps
/// tests portable; binary plists go through `plutil` on macOS.
pub fn read_bundle_id(plist: &Path) -> Option<String> {
    let bytes = std::fs::read(plist).ok()?;
    if bytes.starts_with(b"bplist") {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("/usr/bin/plutil")
                .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
                .arg(plist)
                .output()
                .ok()?;
            if output.status.success() {
                let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                return (!value.is_empty()).then_some(value);
            }
        }
        return None;
    }
    parse_xml_bundle_id(&String::from_utf8_lossy(&bytes))
}

/// Minimal XML plist parser for the CFBundleIdentifier key.
pub fn parse_xml_bundle_id(plist: &str) -> Option<String> {
    let marker = "<key>CFBundleIdentifier</key>";
    let start = plist.find(marker)? + marker.len();
    let rest = &plist[start..];
    let string_start = rest.find("<string>")? + "<string>".len();
    let after = &rest[string_start..];
    let end = after.find("</string>")?;
    let value = after[..end].trim();
    (!value.is_empty() && !value.contains('<')).then(|| value.to_owned())
}

/// Resolve one process to an identity key using bundle id when available.
pub fn resolve_process_identity(
    cache: &BundleIdCache,
    executable: &str,
    name: &str,
) -> AppIdentity {
    if let Some(bundle_id) = cache.bundle_id_for_executable(executable) {
        let label = app_bundle_path(executable)
            .and_then(|bundle| {
                bundle
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| name.to_owned());
        return AppIdentity::bundle(&bundle_id, label);
    }
    if !executable.trim().is_empty() {
        return AppIdentity::path(executable.trim());
    }
    AppIdentity::name(name)
}

/// Build environment variables for a controlled launch that sends an
/// application through its dedicated loopback ingress. Returns `NAME=value`
/// lines; the caller decides whether to copy or launch with them.
pub fn proxy_environment(host: &str, port: u16, excluded: &[String]) -> Vec<(String, String)> {
    let url = format!("http://{host}:{port}");
    let mut no_proxy = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
        "*.local".to_owned(),
        "169.254/16".to_owned(),
        "10/8".to_owned(),
        "172.16/12".to_owned(),
        "192.168/16".to_owned(),
    ];
    no_proxy.extend(excluded.iter().cloned());
    let joined = no_proxy.join(",");
    vec![
        ("HTTP_PROXY".to_owned(), url.clone()),
        ("HTTPS_PROXY".to_owned(), url.clone()),
        ("ALL_PROXY".to_owned(), url.clone()),
        ("http_proxy".to_owned(), url.clone()),
        ("https_proxy".to_owned(), url.clone()),
        ("all_proxy".to_owned(), url),
        ("NO_PROXY".to_owned(), joined.clone()),
        ("no_proxy".to_owned(), joined),
    ]
}

/// Deterministic single-line shell prelude for clipboard/launch preview.
pub fn proxy_environment_text(host: &str, port: u16, excluded: &[String]) -> String {
    proxy_environment(host, port, excluded)
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Opt the ChatGPT desktop bundle's supported Node requests into the launch
/// proxy. This has no effect on native sockets or already-running processes.
pub(crate) fn app_proxy_environment_text(identity_key: &str, host: &str, port: u16) -> String {
    app_proxy_environment(identity_key, host, port)
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn app_proxy_environment(
    identity_key: &str,
    host: &str,
    port: u16,
) -> Vec<(String, String)> {
    let mut env = proxy_environment(host, port, &[]);
    if identity_key == "bundle:com.openai.codex" {
        env.push(("NODE_USE_ENV_PROXY".to_owned(), "1".to_owned()));
    }
    env
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLaunchTarget {
    pub executable: String,
    pub bundle_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRestartProcessOutcome {
    pub was_running: bool,
    pub terminated: u32,
    pub launched: bool,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppRestartResult {
    pub policy_id: String,
    pub label: String,
    pub was_running: bool,
    pub terminated: u32,
    pub launched: bool,
    pub pid: Option<u32>,
    pub executable: String,
}

/// Resolve the executable and bundle of an installed app from its stable
/// identity key. Name/launch identities cannot be turned into a safe launch
/// target and return `None`.
pub fn resolve_app_launch_target(
    identity_key: &str,
    installed: &[InstalledApp],
) -> Option<AppLaunchTarget> {
    if let Some(path) = identity_key.strip_prefix("path:") {
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        return Some(AppLaunchTarget {
            executable: path.to_owned(),
            bundle_path: app_bundle_path(path).map(|bundle| bundle.to_string_lossy().into_owned()),
        });
    }
    if let Some(bundle_id) = identity_key.strip_prefix("bundle:") {
        let app = installed
            .iter()
            .find(|app| app.bundle_id.as_deref() == Some(bundle_id))?;
        let bundle_path = (!app.bundle_path.trim().is_empty()).then(|| app.bundle_path.clone());
        return Some(AppLaunchTarget {
            executable: app.path.clone(),
            bundle_path,
        });
    }
    None
}

/// Whether a running process executable belongs to the app launch target.
pub fn executable_matches_app(executable: &str, target: &AppLaunchTarget) -> bool {
    if executable.is_empty() {
        return false;
    }
    if app_paths_equal(executable, &target.executable) {
        return true;
    }
    let Some(bundle) = target.bundle_path.as_deref() else {
        return false;
    };
    let bundle = bundle.trim_end_matches(['/', '\\']);
    if bundle.is_empty() || app_paths_equal(executable, bundle) {
        return !bundle.is_empty();
    }
    app_path_starts_with(executable, &format!("{bundle}/"))
        || app_path_starts_with(executable, &format!("{bundle}\\"))
}

fn app_paths_equal(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        left.eq_ignore_ascii_case(right)
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn app_path_starts_with(value: &str, prefix: &str) -> bool {
    #[cfg(windows)]
    {
        value
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        value.starts_with(prefix)
    }
}

#[cfg(any(unix, windows))]
const RESTART_TERM_WAIT: std::time::Duration = std::time::Duration::from_secs(4);
#[cfg(unix)]
const RESTART_KILL_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
#[cfg(any(unix, windows))]
const RESTART_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// Quit matching processes, verify they exited, then launch the executable
/// with the dedicated ingress environment. Never launches a second instance
/// while an old process from the same app bundle is still alive.
pub fn restart_app_process(
    target: &AppLaunchTarget,
    env: &[(String, String)],
) -> Result<AppRestartProcessOutcome, String> {
    let executable = target.executable.trim();
    if executable.is_empty() || !Path::new(executable).is_file() {
        return Err(format!("应用可执行文件不存在：{executable}"));
    }
    #[cfg(unix)]
    {
        restart_app_process_unix(target, executable, env)
    }
    #[cfg(windows)]
    {
        restart_app_process_windows(executable, env)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, env);
        Err("当前平台不支持自动重启应用".to_owned())
    }
}

#[cfg(target_os = "macos")]
fn restart_macos_bundle(
    bundle: &str,
    inventory: &crate::processes::ProcessInventory,
    env: &[(String, String)],
) -> Result<AppRestartProcessOutcome, String> {
    let root = Path::new(bundle)
        .canonicalize()
        .map_err(|e| format!("读取应用路径失败：{e}"))?;
    let name = read_plist_string(&root.join("Contents/Info.plist"), "CFBundleExecutable")
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .ok_or("无法确认应用主程序，已取消重启")?;
    let main = root.join("Contents/MacOS").join(name);
    if !main.is_file() {
        return Err("应用主程序不存在，已取消重启".into());
    }
    let matches = |p: &crate::processes::ProcessView| {
        p.uid == inventory.self_uid
            && !p.status.starts_with('Z')
            && Path::new(&p.executable) == main
    };
    let mut running = inventory.processes.iter().filter(|p| matches(p));
    let old = running.next();
    if running.next().is_some() {
        return Err("检测到多个主进程，请先手动退出应用".into());
    }
    if let Some(process) = old {
        if !process.killable {
            return Err("受保护的应用不能重启".into());
        }
        // Ask the registered GUI application to quit. Never signal its helpers
        // or force quit through a save prompt.
        let script = r#"ObjC.import("AppKit");
function run(argv) {
    const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(argv[0]));
    if (!app || app.executableURL.path.js !== argv[1] || !app.terminate) throw Error("quit failed");
}"#;
        let result = std::process::Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", script, "--"])
            .arg(process.pid.to_string())
            .arg(&main)
            .output()
            .map_err(|e| format!("请求应用退出失败：{e}"))?;
        let target = AppLaunchTarget {
            executable: main.display().to_string(),
            bundle_path: None,
        };
        if !result.status.success()
            || !wait_until_gone(
                &target,
                inventory.self_uid,
                &[(process.pid, process.started_at_text.clone())],
                std::time::Duration::from_secs(10),
            )?
        {
            return Err("应用未正常退出，请检查保存提示或手动退出后重试".into());
        }
    }
    let mut open = std::process::Command::new("/usr/bin/open");
    for (key, value) in env {
        open.arg("--env").arg(format!("{key}={value}"));
    }
    let output = open
        .arg(&root)
        .output()
        .map_err(|e| format!("启动应用失败：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "启动应用失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut seen = None;
    while std::time::Instant::now() < deadline {
        let current = crate::processes::list_processes()?;
        if let Some(p) = current
            .processes
            .iter()
            .find(|p| matches(p) && Some(p.pid) != old.map(|p| p.pid))
        {
            if seen == Some(p.pid) {
                return Ok(AppRestartProcessOutcome {
                    was_running: old.is_some(),
                    terminated: u32::from(old.is_some()),
                    launched: true,
                    pid: seen,
                });
            }
            seen = Some(p.pid);
            std::thread::sleep(std::time::Duration::from_secs(1));
        } else if seen.is_some() {
            return Err("应用启动后立即退出，请检查应用日志".into());
        } else {
            std::thread::sleep(RESTART_POLL);
        }
    }
    Err("未检测到新的应用主进程，请手动检查启动状态".into())
}

#[cfg(unix)]
fn restart_app_process_unix(
    target: &AppLaunchTarget,
    executable: &str,
    env: &[(String, String)],
) -> Result<AppRestartProcessOutcome, String> {
    let inventory = crate::processes::list_processes()?;
    // The dev server may be a descendant of the app being restarted.
    let mut pid = std::process::id();
    for _ in 0..inventory.processes.len() {
        if pid <= 1 {
            break;
        }
        let process = inventory
            .processes
            .iter()
            .find(|p| p.pid == pid)
            .ok_or("无法确认 MuxLayer 的启动进程，已取消重启")?;
        if executable_matches_app(&process.executable, target) {
            return Err("此应用正在运行 MuxLayer 会话。请独立启动 MuxLayer 后再重启该应用".into());
        }
        pid = process.ppid;
    }
    #[cfg(target_os = "macos")]
    if let Some(bundle) = target.bundle_path.as_deref() {
        return restart_macos_bundle(bundle, &inventory, env);
    }
    let self_uid = inventory.self_uid;
    let tracked: Vec<(u32, String)> = inventory
        .processes
        .iter()
        .filter(|process| app_process_matches(process, target, self_uid))
        .map(|process| (process.pid, process.started_at_text.clone()))
        .collect();
    let was_running = !tracked.is_empty();
    let mut terminated = 0;
    if was_running {
        let matched = tracked.len() as u32;
        for (pid, _) in &tracked {
            send_kill("-TERM", *pid);
        }
        if wait_until_gone(target, self_uid, &tracked, RESTART_TERM_WAIT)? {
            terminated = matched;
        } else {
            let remaining = still_running(target, self_uid, &tracked)?;
            for (pid, _) in &remaining {
                send_kill("-KILL", *pid);
            }
            if !wait_until_gone(target, self_uid, &tracked, RESTART_KILL_WAIT)? {
                return Err("应用进程未能退出，未重新启动".to_owned());
            }
            terminated = matched;
        }
    }
    spawn_app(executable, env, was_running, terminated)
}

#[cfg(any(unix, windows))]
fn spawn_app(
    executable: &str,
    env: &[(String, String)],
    was_running: bool,
    terminated: u32,
) -> Result<AppRestartProcessOutcome, String> {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(executable);
    command.envs(env.iter().cloned());
    if let Some(parent) = Path::new(executable).parent() {
        command.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("重新启动应用失败：{error}"))?;
    Ok(AppRestartProcessOutcome {
        was_running,
        terminated,
        launched: true,
        pid: Some(child.id()),
    })
}

#[cfg(windows)]
fn restart_app_process_windows(
    executable: &str,
    env: &[(String, String)],
) -> Result<AppRestartProcessOutcome, String> {
    let image = Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(executable);
    let self_pid = std::process::id();
    let matched: Vec<u32> = windows_app_pids(image)?
        .into_iter()
        .filter(|pid| *pid > 1 && *pid != self_pid)
        .collect();
    let was_running = !matched.is_empty();
    let mut terminated = 0;
    if was_running {
        for pid in &matched {
            let _ = windows_command("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output();
        }
        let deadline = std::time::Instant::now() + RESTART_TERM_WAIT;
        loop {
            let remaining: Vec<u32> = windows_app_pids(image)?
                .into_iter()
                .filter(|pid| matched.contains(pid))
                .collect();
            if remaining.is_empty() {
                terminated = matched.len() as u32;
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err("应用进程未能退出，未重新启动".to_owned());
            }
            std::thread::sleep(RESTART_POLL);
        }
    }
    spawn_app(executable, env, was_running, terminated)
}

#[cfg(windows)]
fn windows_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(windows)]
fn windows_app_pids(image: &str) -> Result<Vec<u32>, String> {
    let output = windows_command("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .output()
        .map_err(|error| format!("执行 tasklist 失败：{error}"))?;
    if !output.status.success() {
        return Err("tasklist 返回失败状态".to_owned());
    }
    Ok(parse_windows_tasklist_pids(
        &String::from_utf8_lossy(&output.stdout),
        image,
    ))
}

/// Parse `tasklist /FO CSV /NH` PIDs whose image name matches `image`
/// (Windows image names are case-insensitive).
#[cfg(any(windows, test))]
fn parse_windows_tasklist_pids(output: &str, image: &str) -> Vec<u32> {
    let wanted = image.to_ascii_lowercase();
    output
        .lines()
        .filter_map(|line| {
            let fields = parse_windows_csv_fields(line.trim());
            let name = fields.first()?.to_ascii_lowercase();
            if name != wanted {
                return None;
            }
            fields.get(1)?.trim().parse::<u32>().ok()
        })
        .collect()
}

#[cfg(any(windows, test))]
fn parse_windows_csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => fields.push(std::mem::take(&mut current)),
                _ => current.push(ch),
            }
        }
    }
    if !current.is_empty() || !fields.is_empty() {
        fields.push(current);
    }
    fields
}

#[cfg(unix)]
fn app_process_matches(
    process: &crate::processes::ProcessView,
    target: &AppLaunchTarget,
    self_uid: u32,
) -> bool {
    process.pid > 1
        && !process.is_self
        && process.killable
        && process.uid == self_uid
        && executable_matches_app(&process.executable, target)
}

#[cfg(unix)]
fn send_kill(flag: &str, pid: u32) {
    let _ = std::process::Command::new("/bin/kill")
        .arg(flag)
        .arg(pid.to_string())
        .status();
}

#[cfg(unix)]
fn still_running(
    target: &AppLaunchTarget,
    self_uid: u32,
    tracked: &[(u32, String)],
) -> Result<Vec<(u32, String)>, String> {
    if tracked.is_empty() {
        return Ok(Vec::new());
    }
    let inventory = crate::processes::list_processes()?;
    Ok(tracked
        .iter()
        .filter(|(pid, started_at)| {
            inventory.processes.iter().any(|process| {
                process.pid == *pid
                    && process.started_at_text == *started_at
                    && !process.status.starts_with('Z')
                    && app_process_matches(process, target, self_uid)
            })
        })
        .cloned()
        .collect())
}

#[cfg(unix)]
fn wait_until_gone(
    target: &AppLaunchTarget,
    self_uid: u32,
    tracked: &[(u32, String)],
    budget: std::time::Duration,
) -> Result<bool, String> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        if still_running(target, self_uid, tracked)?.is_empty() {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(RESTART_POLL);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledApp {
    pub identity_key: String,
    pub label: String,
    pub bundle_id: Option<String>,
    pub path: String,
    pub bundle_path: String,
}

fn parse_xml_plist_string(plist: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let start = plist.find(&marker)? + marker.len();
    let rest = &plist[start..];
    let string_start = rest.find("<string>")? + "<string>".len();
    let after = &rest[string_start..];
    let end = after.find("</string>")?;
    let value = after[..end].trim();
    (!value.is_empty() && !value.contains('<')).then(|| value.to_owned())
}

/// Read one string value from an Info.plist (XML directly, binary via plutil).
pub fn read_plist_string(plist: &Path, key: &str) -> Option<String> {
    let bytes = std::fs::read(plist).ok()?;
    if bytes.starts_with(b"bplist") {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(plist)
                .output()
                .ok()?;
            if output.status.success() {
                let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                return (!value.is_empty()).then_some(value);
            }
        }
        return None;
    }
    parse_xml_plist_string(&String::from_utf8_lossy(&bytes), key)
}

fn scan_app_dir(dir: &Path, out: &mut BTreeMap<String, InstalledApp>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("app") {
            continue;
        }
        let label = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_owned();
        if label.is_empty() {
            continue;
        }
        let bundle_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let canonical = bundle_path.to_string_lossy().into_owned();
        let bundle_id = read_bundle_id(&bundle_path.join("Contents/Info.plist"));
        let identity_key = if let Some(id) = bundle_id.as_deref() {
            format!("bundle:{id}")
        } else {
            let executable = read_plist_string(
                &bundle_path.join("Contents/Info.plist"),
                "CFBundleExecutable",
            )
            .unwrap_or_else(|| label.clone());
            format!(
                "path:{}",
                bundle_path
                    .join("Contents/MacOS")
                    .join(executable)
                    .display()
            )
        };
        let executable_path = if identity_key.starts_with("path:") {
            identity_key.trim_start_matches("path:").to_owned()
        } else {
            let executable = read_plist_string(
                &bundle_path.join("Contents/Info.plist"),
                "CFBundleExecutable",
            )
            .unwrap_or_else(|| label.clone());
            bundle_path
                .join("Contents/MacOS")
                .join(executable)
                .to_string_lossy()
                .into_owned()
        };
        out.entry(identity_key.clone()).or_insert(InstalledApp {
            identity_key,
            label,
            bundle_id,
            path: executable_path,
            bundle_path: canonical,
        });
    }
}

/// List installed .app bundles from the standard macOS application folders.
pub fn list_installed_apps() -> Vec<InstalledApp> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    type InstalledAppsCache = Mutex<Option<(Instant, Vec<InstalledApp>)>>;
    static CACHE: OnceLock<InstalledAppsCache> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, apps)) = guard.as_ref() {
        if at.elapsed() < Duration::from_secs(60) {
            return apps.clone();
        }
    }
    let mut out = BTreeMap::new();
    scan_app_dir(Path::new("/Applications"), &mut out);
    scan_app_dir(Path::new("/System/Applications"), &mut out);
    scan_app_dir(Path::new("/System/Applications/Utilities"), &mut out);
    if let Some(home) = std::env::var_os("HOME") {
        scan_app_dir(&PathBuf::from(home).join("Applications"), &mut out);
    }
    let mut apps: Vec<InstalledApp> = out.into_values().collect();
    apps.sort_by_key(|left| left.label.to_lowercase());
    *guard = Some((Instant::now(), apps.clone()));
    apps
}

fn find_app_bundle(identity_key: &str) -> Option<PathBuf> {
    if let Some(path) = identity_key.strip_prefix("path:") {
        return app_bundle_path(path);
    }
    if let Some(bundle_id) = identity_key.strip_prefix("bundle:") {
        return list_installed_apps()
            .into_iter()
            .find(|app| app.bundle_id.as_deref() == Some(bundle_id))
            .map(|app| PathBuf::from(app.bundle_path));
    }
    None
}

fn app_icon_from_bundle(bundle: &Path) -> Option<String> {
    let resources = bundle.join("Contents/Resources");
    let info = bundle.join("Contents/Info.plist");
    let mut icon = read_plist_string(&info, "CFBundleIconFile").map(|name| {
        let candidate = resources.join(&name);
        if candidate.extension().is_some() {
            candidate
        } else {
            resources.join(format!("{name}.icns"))
        }
    });
    if !icon.as_ref().is_some_and(|path| path.exists()) {
        icon = std::fs::read_dir(&resources).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("icns"))
        });
    }
    let icon = icon?;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "muxlayer-icon-{}-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let output = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "png", "-Z", "64"])
        .arg(&icon)
        .arg("--out")
        .arg(&tmp)
        .output()
        .ok()?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let bytes = std::fs::read(&tmp).ok();
    let _ = std::fs::remove_file(&tmp);
    let bytes = bytes?;
    if bytes.is_empty() || bytes.len() > 512 * 1024 {
        return None;
    }
    use base64::Engine as _;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// Return a 64px PNG data URI for an installed application, if resolvable.
pub fn app_icon_data_uri(identity_key: &str) -> Option<String> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<BTreeMap<String, Option<String>>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Some(cached) = lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(identity_key)
        .cloned()
    {
        return cached;
    }
    let resolved = find_app_bundle(identity_key).and_then(|bundle| app_icon_from_bundle(&bundle));
    lock.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(identity_key.to_owned(), resolved.clone());
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_bundle_path_finds_outermost_app_for_helpers() {
        let chrome = app_bundle_path("/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper");
        assert_eq!(
            chrome.unwrap().to_string_lossy(),
            "/Applications/Google Chrome.app"
        );
        let chatgpt = app_bundle_path(
            "/Applications/ChatGPT.app/Contents/Resources/Spot.app/Contents/MacOS/Spot",
        );
        assert_eq!(
            chatgpt.unwrap().to_string_lossy(),
            "/Applications/ChatGPT.app"
        );
        let codex = app_bundle_path("/Applications/ChatGPT.app/Contents/Frameworks/Codex Framework.framework/Versions/1/Helpers/Codex (Aperitif).app/Contents/MacOS/Codex (Aperitif)");
        assert_eq!(
            codex.unwrap().to_string_lossy(),
            "/Applications/ChatGPT.app"
        );
        assert_eq!(
            app_bundle_path("/usr/bin/curl").map(|path| path.to_string_lossy().into_owned()),
            None
        );
    }

    #[test]
    fn nested_helpers_resolve_to_the_outer_application_bundle_id_and_label() {
        let root = std::env::temp_dir().join(format!("muxlayer-apps-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("ChatGPT.app");
        std::fs::create_dir_all(app.join("Contents/Resources/Spot.app/Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0"?><plist><dict><key>CFBundleIdentifier</key><string>com.openai.codex</string></dict></plist>"#,
        )
        .unwrap();
        let spot = app.join("Contents/Resources/Spot.app/Contents/MacOS/Spot");
        std::fs::write(&spot, b"").unwrap();
        let cache = BundleIdCache::new();
        let identity = resolve_process_identity(&cache, spot.to_str().unwrap(), "Spot");
        assert_eq!(identity.key, "bundle:com.openai.codex");
        assert_eq!(identity.label, "ChatGPT");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_nodeservice_helper_inside_chatgpt_is_attributed_to_the_app_bundle() {
        // Real ChatGPT tree: the node.mojom.NodeService process runs from the
        // nested Codex (Aperitif).app inside ChatGPT.app; the outermost bundle
        // owns the identity even though the helper has its own bundle.
        let root =
            std::env::temp_dir().join(format!("muxlayer-apps-nodeservice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("ChatGPT.app");
        let helper_dir = app.join(
            "Contents/Frameworks/Codex Framework.framework/Versions/159.0.8154.113/Helpers/Codex (Aperitif).app/Contents/MacOS",
        );
        std::fs::create_dir_all(&helper_dir).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0"?><plist><dict><key>CFBundleIdentifier</key><string>com.openai.codex</string></dict></plist>"#,
        )
        .unwrap();
        let helper = helper_dir.join("Codex (Aperitif)");
        std::fs::write(&helper, b"").unwrap();
        let cache = BundleIdCache::new();
        let identity =
            resolve_process_identity(&cache, helper.to_str().unwrap(), "Codex (Aperitif)");
        assert_eq!(identity.key, "bundle:com.openai.codex");
        assert_eq!(identity.label, "ChatGPT");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn standalone_node_process_outside_an_app_is_never_guessed_from_its_name() {
        // A node/NodeService process living outside any .app (for example a
        // per-session runtime under Application Support) keeps its own path
        // identity; process names containing node/helper never imply ChatGPT.
        let root =
            std::env::temp_dir().join(format!("muxlayer-apps-node-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("Codex/artifact-sessions/runtime/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let node = bin.join("node");
        std::fs::write(&node, b"").unwrap();
        let cache = BundleIdCache::new();
        let identity = resolve_process_identity(&cache, node.to_str().unwrap(), "NodeService");
        assert_eq!(identity.key, format!("path:{}", node.to_str().unwrap()));
        assert_eq!(identity.kind, IdentityKind::Path);
        assert_ne!(identity.key, "bundle:com.openai.codex");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn xml_bundle_id_parser_reads_cf_bundle_identifier() {
        let plist = r#"<?xml version="1.0"?>
<plist><dict>
  <key>CFBundleName</key><string>Demo</string>
  <key>CFBundleIdentifier</key><string>com.example.demo</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
</dict></plist>"#;
        assert_eq!(
            parse_xml_bundle_id(plist).as_deref(),
            Some("com.example.demo")
        );
        assert_eq!(parse_xml_bundle_id("<plist><dict/></plist>"), None);
    }

    #[test]
    fn identity_keys_round_trip_and_label() {
        let bundle = AppIdentity::bundle("com.example.demo", "Demo");
        assert_eq!(bundle.key, "bundle:com.example.demo");
        assert_eq!(
            AppIdentity::from_key(&bundle.key).unwrap().kind,
            IdentityKind::Bundle
        );
        let path = AppIdentity::path("/usr/bin/curl");
        assert_eq!(path.key, "path:/usr/bin/curl");
        assert_eq!(path.label, "curl");
        assert!(AppIdentity::from_key("pid:123").is_none());
    }

    #[test]
    fn proxy_environment_sets_all_standard_variables_and_no_proxy() {
        let vars = proxy_environment("127.0.0.1", 7891, &["*.internal".to_owned()]);
        let map: BTreeMap<String, String> = vars.into_iter().collect();
        assert_eq!(map.get("HTTP_PROXY").unwrap(), "http://127.0.0.1:7891");
        assert_eq!(map.get("HTTPS_PROXY").unwrap(), "http://127.0.0.1:7891");
        assert_eq!(map.get("ALL_PROXY").unwrap(), "http://127.0.0.1:7891");
        assert!(map.get("NO_PROXY").unwrap().contains("localhost"));
        assert!(map.get("NO_PROXY").unwrap().contains("*.internal"));
        let text = proxy_environment_text("127.0.0.1", 7891, &[]);
        assert!(text.contains("HTTP_PROXY=http://127.0.0.1:7891"));
        assert!(!text.contains('\n'));
    }

    #[test]
    fn app_proxy_environment_opts_codex_into_node_env_proxy_only() {
        let codex: BTreeMap<String, String> =
            app_proxy_environment("bundle:com.openai.codex", "127.0.0.1", 41000)
                .into_iter()
                .collect();
        assert_eq!(
            codex.get("NODE_USE_ENV_PROXY").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            codex.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:41000")
        );
        let other: BTreeMap<String, String> =
            app_proxy_environment("bundle:com.example.other", "127.0.0.1", 41000)
                .into_iter()
                .collect();
        assert!(!other.contains_key("NODE_USE_ENV_PROXY"));
        assert_eq!(
            app_proxy_environment_text("bundle:com.openai.codex", "127.0.0.1", 41000),
            "HTTP_PROXY=http://127.0.0.1:41000 HTTPS_PROXY=http://127.0.0.1:41000 ALL_PROXY=http://127.0.0.1:41000 http_proxy=http://127.0.0.1:41000 https_proxy=http://127.0.0.1:41000 all_proxy=http://127.0.0.1:41000 NO_PROXY=localhost,127.0.0.1,::1,*.local,169.254/16,10/8,172.16/12,192.168/16 no_proxy=localhost,127.0.0.1,::1,*.local,169.254/16,10/8,172.16/12,192.168/16 NODE_USE_ENV_PROXY=1"
        );
    }

    #[test]
    fn launch_target_resolves_bundle_and_path_but_not_name_or_launch() {
        let installed = vec![InstalledApp {
            identity_key: "bundle:com.openai.codex".to_owned(),
            label: "ChatGPT".to_owned(),
            bundle_id: Some("com.openai.codex".to_owned()),
            path: "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT".to_owned(),
            bundle_path: "/Applications/ChatGPT.app".to_owned(),
        }];
        assert_eq!(
            resolve_app_launch_target("bundle:com.openai.codex", &installed),
            Some(AppLaunchTarget {
                executable: "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT".to_owned(),
                bundle_path: Some("/Applications/ChatGPT.app".to_owned()),
            })
        );
        assert_eq!(
            resolve_app_launch_target("path:/usr/local/bin/demo", &installed),
            Some(AppLaunchTarget {
                executable: "/usr/local/bin/demo".to_owned(),
                bundle_path: None,
            })
        );
        assert_eq!(resolve_app_launch_target("name:demo", &installed), None);
        assert_eq!(resolve_app_launch_target("launch:demo", &installed), None);
        assert_eq!(
            resolve_app_launch_target("bundle:com.example.missing", &installed),
            None
        );
    }

    #[test]
    fn executable_matching_covers_nested_helpers_only_within_the_bundle() {
        let target = AppLaunchTarget {
            executable: "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT".to_owned(),
            bundle_path: Some("/Applications/ChatGPT.app".to_owned()),
        };
        assert!(executable_matches_app(
            "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT",
            &target
        ));
        assert!(executable_matches_app(
            "/Applications/ChatGPT.app/Contents/Frameworks/Codex Framework.framework/Versions/1/Helpers/Codex (Aperitif).app/Contents/MacOS/Codex (Aperitif)",
            &target
        ));
        assert!(!executable_matches_app(
            "/Applications/ChatGPT Classic.app/Contents/MacOS/ChatGPT Classic",
            &target
        ));
        assert!(!executable_matches_app("/usr/bin/curl", &target));
        assert!(!executable_matches_app("", &target));
        let command = AppLaunchTarget {
            executable: "/usr/local/bin/demo".to_owned(),
            bundle_path: None,
        };
        assert!(executable_matches_app("/usr/local/bin/demo", &command));
        assert!(!executable_matches_app(
            "/usr/local/bin/demo-helper",
            &command
        ));
    }

    #[test]
    fn windows_tasklist_pid_parsing_is_case_insensitive_and_quoted() {
        let output = concat!(
            "\"ChatGPT.exe\",\"1200\",\"Console\",\"1\",\"123,456 K\"\r\n",
            "\"chatgpt.exe\",\"1300\",\"Console\",\"1\",\"1,024 K\"\r\n",
            "\"Notepad.exe\",\"44\",\"Console\",\"1\",\"10 K\"\r\n",
            "信息: 没有运行的任务匹配指定标准。\r\n",
        );
        assert_eq!(
            parse_windows_tasklist_pids(output, "ChatGPT.exe"),
            vec![1200, 1300]
        );
        assert!(parse_windows_tasklist_pids(output, "Missing.exe").is_empty());
    }

    #[cfg(target_os = "macos")]
    struct KillOnDrop(u32);

    #[cfg(target_os = "macos")]
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/bin/kill")
                .args(["-KILL", &self.0.to_string()])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }

    #[cfg(target_os = "macos")]
    fn macos_pid_alive(pid: u32) -> bool {
        std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()
            .map(|output| {
                output.status.success()
                    && !String::from_utf8_lossy(&output.stdout).trim().is_empty()
            })
            .unwrap_or(false)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn restart_app_process_quits_old_instance_and_launches_with_ingress_env() {
        use std::time::{Duration, Instant};

        let root = std::env::temp_dir().join(format!(
            "muxlayer-restart-probe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("probe.c");
        let executable = root.join("RestartProbe");
        std::fs::write(
            &source,
            "#include <unistd.h>\nint main(void){sleep(30);return 0;}\n",
        )
        .unwrap();
        let compiled = std::process::Command::new("cc")
            .arg("-o")
            .arg(&executable)
            .arg(&source)
            .status();
        assert!(
            compiled.map(|status| status.success()).unwrap_or(false),
            "cc must compile the probe binary"
        );

        let mut old = std::process::Command::new(&executable).spawn().unwrap();
        let old_guard = KillOnDrop(old.id());
        let target = AppLaunchTarget {
            executable: executable.to_string_lossy().into_owned(),
            bundle_path: None,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !macos_pid_alive(old.id()) {
            assert!(Instant::now() < deadline, "probe process did not start");
            std::thread::sleep(Duration::from_millis(50));
        }

        let env = vec![
            ("HTTP_PROXY".to_owned(), "http://127.0.0.1:40100".to_owned()),
            ("NODE_USE_ENV_PROXY".to_owned(), "1".to_owned()),
        ];
        let outcome = restart_app_process(&target, &env).expect("restart succeeds");
        let new_pid = outcome.pid.expect("new pid");
        let new_guard = KillOnDrop(new_pid);
        let _ = old.try_wait();

        assert!(outcome.was_running);
        assert_eq!(outcome.terminated, 1);
        assert!(outcome.launched);
        assert_ne!(new_pid, old.id());
        assert!(
            !macos_pid_alive(old.id()),
            "old instance must be gone before relaunch"
        );
        assert!(macos_pid_alive(new_pid), "new instance must be running");
        let environment = std::process::Command::new("/bin/ps")
            .args(["eww", "-p", &new_pid.to_string()])
            .output()
            .unwrap();
        let environment = String::from_utf8_lossy(&environment.stdout);
        assert!(
            environment.contains("HTTP_PROXY=http://127.0.0.1:40100"),
            "launch must inject the dedicated ingress proxy: {environment}"
        );
        assert!(environment.contains("NODE_USE_ENV_PROXY=1"));

        drop(old_guard);
        drop(new_guard);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn restart_bundle_preserves_helpers_and_requires_live_main() {
        let root = std::env::temp_dir().join(format!("MuxRestart-{}.app", std::process::id()));
        let bin = root.join("Contents/MacOS");
        std::fs::create_dir_all(&bin).unwrap();
        let root = root.canonicalize().unwrap();
        let bin = root.join("Contents/MacOS");
        let main = bin.join("Probe");
        std::fs::write(root.join("Contents/Info.plist"),format!("<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Probe</string><key>CFBundleIdentifier</key><string>test.muxlayer.probe{}</string><key>CFBundlePackageType</key><string>APPL</string><key>LSUIElement</key><true/></dict></plist>",std::process::id())).unwrap();
        let source = root.join("probe.m");
        std::fs::write(
            &source,
            r#"#import <Cocoa/Cocoa.h>
int main(int argc, char **argv) { @autoreleasepool {
    if(argc>1 && !strcmp(argv[1],"30")) {sleep(30); return 0;}
    if (!getenv("HTTP_PROXY") || strcmp(getenv("HTTP_PROXY"),"http://127.0.0.1:40100")) return 1;
    alarm(30);
    [[NSApplication sharedApplication] run];
} }"#,
        )
        .unwrap();
        assert!(std::process::Command::new("cc")
            .args(["-framework", "Cocoa", "-o"])
            .arg(&main)
            .arg(&source)
            .status()
            .unwrap()
            .success());
        let helper = bin.join("Helper");
        std::fs::copy(&main, &helper).unwrap();
        let mut child = std::process::Command::new(helper)
            .arg("30")
            .spawn()
            .unwrap();
        let _guard = KillOnDrop(child.id());
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(child.try_wait().unwrap().is_none());
        let target = AppLaunchTarget {
            executable: main.display().to_string(),
            bundle_path: Some(root.display().to_string()),
        };
        let env = [(
            "HTTP_PROXY".to_string(),
            "http://127.0.0.1:40100".to_string(),
        )];
        let first = restart_app_process(&target, &env).unwrap();
        let _first = KillOnDrop(first.pid.unwrap());
        assert!(
            child.try_wait().unwrap().is_none(),
            "must not kill unrelated helpers"
        );
        assert!(!first.was_running);
        let second = restart_app_process(&target, &env).unwrap();
        let _second = KillOnDrop(second.pid.unwrap());
        assert!(second.was_running && second.terminated == 1);
        assert_ne!(first.pid, second.pid);
        assert!(macos_pid_alive(second.pid.unwrap()));
        assert!(
            restart_app_process(&target, &[("HTTP_PROXY".into(), "invalid".into())]).is_err(),
            "early exit must not report success"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn restart_bundle_protects_host_session() {
        const HOST: &str = "MUX_TEST_RESTART_HOST";
        if let Some(path) = std::env::var_os(HOST) {
            let main = PathBuf::from(path);
            let target = AppLaunchTarget {
                executable: main.display().to_string(),
                bundle_path: app_bundle_path(main.to_str().unwrap())
                    .map(|p| p.display().to_string()),
            };
            let error = restart_app_process(&target, &[]).unwrap_err();
            assert!(error.contains("MuxLayer"), "{error}");
            return;
        }
        // A temporary executable stands in for the application hosting MuxLayer.
        let root = std::env::temp_dir().join(format!("RestartHost-{}.app", std::process::id()));
        std::fs::create_dir_all(root.join("Contents/MacOS")).unwrap();
        let main = root.canonicalize().unwrap().join("Contents/MacOS/Host");
        let source = root.join("host.c");
        std::fs::write(
            &source,
            r#"#include <unistd.h>
#include <sys/wait.h>
int main(int argc,char **argv) {
    if(argc<2) return 1;
    if(!fork()) {execl(argv[1],argv[1],"restart_bundle_protects_host_session",NULL); _exit(1);}
    int status; wait(&status); return status!=0;
}"#,
        )
        .unwrap();
        assert!(std::process::Command::new("cc")
            .arg("-o")
            .arg(&main)
            .arg(source)
            .status()
            .unwrap()
            .success());
        let status = std::process::Command::new(&main)
            .arg(std::env::current_exe().unwrap())
            .env(HOST, &main)
            .status()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            status.success(),
            "restart terminated its own host: {status}"
        );
    }
}
