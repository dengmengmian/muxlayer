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
    let mut env = proxy_environment_text(host, port, &[]);
    if identity_key == "bundle:com.openai.codex" {
        env.push_str(" NODE_USE_ENV_PROXY=1");
    }
    env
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
}
