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

/// Pure path check: find the nearest enclosing `.app` bundle of an
/// executable path. Works for helper processes inside `Foo.app/Contents/...`.
pub fn app_bundle_path(executable: &str) -> Option<PathBuf> {
    let path = Path::new(executable);
    let mut current: Option<&Path> = Some(path);
    while let Some(candidate) = current {
        if candidate
            .extension()
            .is_some_and(|extension| extension == "app")
        {
            return Some(candidate.to_path_buf());
        }
        current = candidate.parent();
    }
    // Paths outside a bundle may point at `.../Foo.app/Contents/MacOS/Foo`
    // with unusual extensions; the loop above covers standard layouts.
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_bundle_path_finds_enclosing_app_for_helpers() {
        let bundle = app_bundle_path("/Applications/Google Chrome.app/Contents/Frameworks/Chrome Helper.app/Contents/MacOS/Chrome Helper");
        assert_eq!(
            bundle.unwrap().to_string_lossy(),
            "/Applications/Google Chrome.app/Contents/Frameworks/Chrome Helper.app"
        );
        assert_eq!(
            app_bundle_path("/usr/bin/curl").map(|path| path.to_string_lossy().into_owned()),
            None
        );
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
