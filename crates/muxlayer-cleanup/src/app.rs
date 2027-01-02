//! R3 — macOS application discovery, ownership evidence and leftover scanning.
//!
//! `ApplicationDetector` reads `Info.plist` (XML or binary plist), bundle
//! structure, optional `codesign` metadata, MAS receipts, Homebrew Caskroom
//! records and pkg receipts. Association evidence is layered:
//! L1 exact (bundle-id named directories, verified container metadata,
//! exclusive App Group entitlement, LaunchAgent Program inside the bundle),
//! L2 strong (label/name match without program evidence), L3 heuristic
//! (display-name similarity, never default-selected) and shared/protected
//! (never selectable). Directory names alone never authorize deletion.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::accounting::{stat_file, summarize_dir_fast};
use crate::platform::meta_mtime_ms;
use crate::plist_min::{read_plist, PlValue};
use crate::proc::run_command;
use crate::inventory_source::{FsInventorySource, InventorySource};
use crate::protection::ProtectionPolicy;
use crate::util::{compact_name, fnv1a_hex, is_reverse_dns, slugify};

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunningApp {
    pub bundle_id: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSize {
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub size_known: bool,
}

/// Explicit evidence level for an application entry. Enrichment may only add
/// facts; it never silently upgrades an unverified bundle to a trusted one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationEvidenceState {
    /// Lightweight discovery: bundle id / path / running state only.
    #[default]
    Discovered,
    /// Signature/ownership metadata was probed and returned a definite answer.
    OwnershipVerified,
    /// The application is currently running; destructive actions are limited.
    Running,
    /// Shared containers / data relations were observed.
    Shared,
    /// Duplicate bundle copies or conflicting ownership evidence.
    Conflicting,
    /// Evidence is missing, incomplete or probing failed.
    Unknown,
    /// Cached evidence no longer matches the current application set.
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
    pub build_version: Option<String>,
    pub path: String,
    pub bundle_dir: String,
    pub is_system: bool,
    pub is_self: bool,
    pub is_running: bool,
    pub running_known: bool,
    pub size: AppSize,
    /// True when codesign gave a definite answer (signed / not signed).
    pub signed: Option<bool>,
    pub team_id: Option<String>,
    pub signer: Option<String>,
    pub source: String,
    pub source_detail: Option<String>,
    pub last_used_ms: Option<i64>,
    pub official_uninstall: bool,
    pub official_reasons: Vec<String>,
    pub incomplete_bundle: bool,
    pub has_mas_receipt: bool,
    pub sensitive: bool,
    pub protected: bool,
    pub protected_reason: Option<String>,
    pub blocked_reasons: Vec<String>,
    pub uninstallable: bool,
    pub batch_eligible: bool,
    pub same_bundle_copies: Vec<String>,
    /// Explicit evidence state used by cleanup qualification decisions.
    #[serde(default)]
    pub evidence_state: ApplicationEvidenceState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppDiscovery {
    pub apps: Vec<AppInfo>,
    pub errors: Vec<String>,
    pub scanned_at_ms: i64,
    pub running_known: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssociationItem {
    pub id: String,
    pub path: String,
    pub label: String,
    pub category: String,
    /// L1 exact: exact_bundle_id | container_metadata | app_group_entitlement | launch_agent_program
    /// L2: strong_label | container_name_only
    /// L3: heuristic; shared/protected/system_level are non-selectable.
    pub evidence: String,
    pub confidence: String,
    pub tier: String,
    pub kind: String,
    pub risk: String,
    pub size_known: bool,
    pub accessible: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub mtime_ms: Option<i64>,
    pub selectable: bool,
    pub default_selected_deep: bool,
    pub batch_allowed: bool,
    pub shared: bool,
    pub shared_reasons: Vec<String>,
    pub protected: bool,
    pub protected_reason: Option<String>,
    pub system_level: bool,
    pub reason: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssociationScan {
    pub app_id: String,
    pub app_path: String,
    pub app_running: bool,
    pub running_known: bool,
    pub scanned_at_ms: i64,
    pub items: Vec<AssociationItem>,
    pub warnings: Vec<String>,
    pub group_claims_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverItem {
    pub id: String,
    pub path: String,
    pub label: String,
    pub category: String,
    pub evidence: String,
    pub confidence: String,
    pub risk: String,
    pub kind: String,
    pub size_known: bool,
    pub accessible: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub mtime_ms: Option<i64>,
    pub selectable: bool,
    pub shared: bool,
    pub protected: bool,
    pub protected_reason: Option<String>,
    pub system_level: bool,
    pub reason: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverScan {
    pub items: Vec<LeftoverItem>,
    pub scanned_at_ms: i64,
    pub warnings: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct DiscoverInput<'a> {
    pub home: &'a Path,
    pub extra_dirs: &'a [PathBuf],
    pub running: &'a [RunningApp],
    pub running_known: bool,
    pub self_path: Option<&'a str>,
    pub policy: &'a ProtectionPolicy,
    /// Run `codesign` for signature/team information (disabled in unit tests).
    pub probe_tools: bool,
    pub pkg_receipts: &'a [String],
    pub caskroom_dirs: &'a [PathBuf],
    pub include_system: bool,
    /// Overrides `/Applications` (tests use a temporary directory).
    pub apps_dir: Option<&'a Path>,
    /// Overrides `/System/Applications` (tests use a temporary directory).
    pub system_dir: Option<&'a Path>,
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const SENSITIVE_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password.",
    "com.agilebits.",
    "com.bitwarden.",
    "org.keepassxc.",
    "com.lastpass.",
    "com.nordpass.",
    "com.dashlane.",
    "com.apple.keychainaccess",
];

const BROWSER_BUNDLE_PREFIXES: &[&str] = &[
    "com.google.chrome",
    "org.chromium.chromium",
    "com.microsoft.edgemac",
    "org.mozilla.firefox",
    "com.brave.browser",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "com.kagi.kagimacoscore",
    "company.thebrowser.browser",
];

const GENERIC_HEURISTIC_WORDS: &[&str] = &[
    "data",
    "app",
    "apps",
    "support",
    "cache",
    "caches",
    "logs",
    "log",
    "com",
    "net",
    "org",
    "apple",
    "system",
    "library",
    "application",
    "applications",
    "preferences",
    "backup",
    "backups",
    "cache-data",
];

pub fn is_sensitive_bundle(bundle_id: Option<&str>) -> bool {
    bundle_id
        .map(|b| {
            let b = b.to_ascii_lowercase();
            SENSITIVE_BUNDLE_PREFIXES
                .iter()
                .any(|p| b == *p || b.starts_with(p))
        })
        .unwrap_or(false)
}

pub fn is_browser_bundle(bundle_id: Option<&str>) -> bool {
    bundle_id
        .map(|b| {
            let b = b.to_ascii_lowercase();
            BROWSER_BUNDLE_PREFIXES
                .iter()
                .any(|p| b == *p || b.starts_with(p))
        })
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Tool helpers (read-only codesign)
// ---------------------------------------------------------------------------

fn tool_env(home: &Path) -> Vec<(OsString, OsString)> {
    vec![
        (
            OsString::from("PATH"),
            OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"),
        ),
        (OsString::from("HOME"), home.as_os_str().to_os_string()),
        (OsString::from("LC_ALL"), OsString::from("C")),
    ]
}

fn run_tool(
    home: &Path,
    program: &str,
    args: &[&str],
    timeout_ms: u64,
) -> Option<crate::proc::CmdOutput> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let env = tool_env(home);
    let out = run_command(
        std::ffi::OsStr::new(program),
        &args,
        None,
        &env,
        Duration::from_millis(timeout_ms),
        512 * 1024,
    );
    if out.spawn_error.is_some() {
        return None;
    }
    Some(out)
}

#[derive(Debug, Clone, Default)]
pub struct SignatureInfo {
    pub signed: Option<bool>,
    pub team_id: Option<String>,
    pub signer: Option<String>,
    pub identifier: Option<String>,
}

pub fn parse_codesign_dv(text: &str) -> SignatureInfo {
    let mut info = SignatureInfo::default();
    if text.contains("not signed at all") {
        info.signed = Some(false);
        return info;
    }
    let mut saw_identifier = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Identifier=") {
            saw_identifier = true;
            info.identifier = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("TeamIdentifier=") {
            let v = rest.trim();
            if !v.is_empty() && v != "not set" {
                info.team_id = Some(v.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("Authority=") {
            if info.signer.is_none() {
                info.signer = Some(rest.trim().to_string());
            }
        }
    }
    if saw_identifier {
        info.signed = Some(true);
    }
    info
}

fn cache_key(path: &Path) -> (String, i64, u64) {
    use crate::fsmeta::MetaExt;
    let meta = fs::symlink_metadata(path).ok();
    (
        path.to_string_lossy().into_owned(),
        meta.as_ref().map(meta_mtime_ms).unwrap_or(0),
        meta.as_ref().map(|m| m.ino()).unwrap_or(0),
    )
}

#[allow(clippy::type_complexity)]
fn probe_signature(home: &Path, bundle_path: &Path) -> SignatureInfo {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(String, i64, u64), SignatureInfo>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = cache_key(bundle_path);
    if let Ok(g) = cache.lock() {
        if let Some(v) = g.get(&key) {
            return v.clone();
        }
    }
    let info = (|| {
        let Some(out) = crate::proc::with_reason("codesign_signature", || {
            run_tool(
                home,
                "/usr/bin/codesign",
                &["-dv", "--verbose=4", &bundle_path.to_string_lossy()],
                4000,
            )
        }) else {
            return SignatureInfo::default();
        };
        let combined = format!("{}\n{}", out.stdout_lossy(), out.stderr_lossy());
        let mut info = parse_codesign_dv(&combined);
        if info.signed.is_none() && out.ok() {
            info.signed = Some(true);
        }
        info
    })();
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 512 {
            g.clear();
        }
        g.insert(key, info.clone());
    }
    info
}

/// Public wrapper used by the desktop adapter for on-demand per-app enrichment.
pub fn probe_app_signature(home: &Path, bundle_path: &Path) -> SignatureInfo {
    probe_signature(home, bundle_path)
}

/// Recompute the evidence state from current facts. Enrichment only adds
/// signature facts, so a lightweight app stays `Discovered` until it is
/// actually probed; conflicts and incomplete metadata remain conservative.
pub fn evidence_state_for(
    app: &AppInfo,
    enriched_probe_done: bool,
) -> ApplicationEvidenceState {
    if app.incomplete_bundle || app.bundle_id.is_none() {
        return ApplicationEvidenceState::Unknown;
    }
    if !app.same_bundle_copies.is_empty() {
        return ApplicationEvidenceState::Conflicting;
    }
    if app.running_known && app.is_running {
        return ApplicationEvidenceState::Running;
    }
    if enriched_probe_done {
        match app.signed {
            Some(true) => ApplicationEvidenceState::OwnershipVerified,
            _ => ApplicationEvidenceState::Unknown,
        }
    } else {
        ApplicationEvidenceState::Discovered
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntitlementsProbe {
    Groups(Vec<String>),
    NotSigned,
    Unknown,
}

/// Read `com.apple.security.application-groups` for an application bundle.
#[allow(clippy::type_complexity)]
pub fn probe_app_groups(home: &Path, bundle_path: &Path) -> EntitlementsProbe {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(String, i64, u64), EntitlementsProbe>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = cache_key(bundle_path);
    if let Ok(g) = cache.lock() {
        if let Some(v) = g.get(&key) {
            return v.clone();
        }
    }
    let probe = (|| {
        let Some(out) = crate::proc::with_reason("codesign_entitlements", || {
            run_tool(
                home,
                "/usr/bin/codesign",
                &[
                    "-d",
                    "--entitlements",
                    "-",
                    "--xml",
                    &bundle_path.to_string_lossy(),
                ],
                4000,
            )
        }) else {
            return EntitlementsProbe::Unknown;
        };
        let combined = format!("{}\n{}", out.stdout_lossy(), out.stderr_lossy());
        if combined.contains("not signed at all") {
            return EntitlementsProbe::NotSigned;
        }
        let Some(start) = combined.find("<?xml") else {
            return EntitlementsProbe::Unknown;
        };
        let xml = &combined[start..];
        match crate::plist_min::parse_plist(xml.as_bytes()) {
            Ok(v) => {
                let groups = v
                    .get_strings("com.apple.security.application-groups")
                    .into_iter()
                    .filter(|g| g.starts_with("group.") && is_reverse_dns(g))
                    .collect();
                EntitlementsProbe::Groups(groups)
            }
            Err(_) => EntitlementsProbe::Unknown,
        }
    })();
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 512 {
            g.clear();
        }
        g.insert(key, probe.clone());
    }
    probe
}

/// Collect application-group claims for every installed app that has a
/// bundle id. Returns (group -> bundle ids, claims_complete).
pub fn collect_group_claims(home: &Path, apps: &[AppInfo]) -> (HashMap<String, Vec<String>>, bool) {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let mut complete = true;
    let targets: Vec<&AppInfo> = apps
        .iter()
        .filter(|a| !a.is_system && a.bundle_id.is_some())
        .collect();
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(6, 10))
        .unwrap_or(8);
    let probes = parallel_map(&targets, workers, |app| {
        probe_app_groups(home, Path::new(&app.path))
    });
    for (app, probe) in targets.iter().zip(probes) {
        let Some(bid) = app.bundle_id.as_deref() else {
            continue;
        };
        match probe {
            EntitlementsProbe::Groups(groups) => {
                for g in groups {
                    let entry = map.entry(g).or_default();
                    if !entry.iter().any(|b| b.eq_ignore_ascii_case(bid)) {
                        entry.push(bid.to_string());
                    }
                }
            }
            EntitlementsProbe::NotSigned => {}
            EntitlementsProbe::Unknown => complete = false,
        }
    }
    (map, complete)
}

// ---------------------------------------------------------------------------
// App discovery
// ---------------------------------------------------------------------------

fn bundle_display_name(bundle: &Path) -> String {
    bundle
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".app").to_string())
        .unwrap_or_else(|| "App".to_string())
}

struct BundleMeta {
    name: String,
    display_name: String,
    bundle_id: Option<String>,
    version: Option<String>,
    build_version: Option<String>,
    incomplete: bool,
}

#[allow(dead_code)]
fn _executable_anchor(_: &str) {}

fn read_bundle_meta(bundle: &Path) -> BundleMeta {
    let fallback = bundle_display_name(bundle);
    let plist_path = bundle.join("Contents/Info.plist");
    let Ok(value) = read_plist(&plist_path) else {
        return BundleMeta {
            name: fallback.clone(),
            display_name: fallback,
            bundle_id: None,
            version: None,
            build_version: None,
            incomplete: true,
        };
    };
    let name = value
        .get_str("CFBundleName")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.clone());
    let display_name = value
        .get_str("CFBundleDisplayName")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.clone());
    let bundle_id = value
        .get_str("CFBundleIdentifier")
        .map(|s| s.trim().to_string())
        .filter(|s| is_reverse_dns(s));
    let version = value
        .get_str("CFBundleShortVersionString")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let build_version = value
        .get_str("CFBundleVersion")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let has_pkg_type = value
        .get_str("CFBundlePackageType")
        .map(|t| t.eq_ignore_ascii_case("APPL"))
        .unwrap_or(true);
    BundleMeta {
        name,
        display_name,
        bundle_id,
        version,
        build_version,
        incomplete: !has_pkg_type && value.get("CFBundleExecutable").is_none(),
    }
}

fn non_empty_dir(path: &Path) -> bool {
    let Ok(mut rd) = fs::read_dir(path) else {
        return false;
    };
    rd.next().is_some()
}

fn official_reasons_for(bundle: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let contents = bundle.join("Contents");
    if non_empty_dir(&contents.join("Library/LaunchDaemons")) {
        out.push("launch_daemon".to_string());
    }
    if non_empty_dir(&contents.join("Library/PrivilegedHelperTools")) {
        out.push("privileged_helper".to_string());
    }
    if non_empty_dir(&contents.join("Library/SystemExtensions")) {
        out.push("system_extension".to_string());
    }
    if non_empty_dir(&contents.join("Extensions")) {
        if let Ok(rd) = fs::read_dir(contents.join("Extensions")) {
            if rd.into_iter().flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                n.ends_with(".appex") || n.ends_with(".systemextension")
            }) {
                out.push("system_extension".to_string());
            }
        }
    }
    if let Ok(rd) = fs::read_dir(contents.join("PlugIns")) {
        if rd.into_iter().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".systemextension")
        }) {
            out.push("network_extension".to_string());
        }
    }
    if non_empty_dir(&contents.join("Library/LoginItems")) {
        out.push("login_items".to_string());
    }
    if non_empty_dir(&contents.join("Library/LaunchAgents")) {
        // User-level LaunchAgents can be removed by our flow (quarantine) only
        // when cleaned explicitly; not an official-uninstaller blocker.
    }
    let mut has_kext = non_empty_dir(&contents.join("Library/Extensions"));
    if !has_kext {
        if let Ok(rd) = fs::read_dir(contents.join("Frameworks")) {
            has_kext = rd.flatten().any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".kext")
            });
        }
    }
    if has_kext {
        out.push("kernel_extension".to_string());
    }
    out.sort();
    out.dedup();
    out
}

#[allow(clippy::type_complexity)]
fn path_size(path: &Path) -> (AppSize, Option<i64>, Option<String>) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<
        Mutex<HashMap<(String, i64, u64), (AppSize, Option<i64>, Option<String>)>>,
    > = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = cache_key(path);
    if let Ok(g) = cache.lock() {
        if let Some(v) = g.get(&key) {
            return v.clone();
        }
    }
    let result = path_size_inner(path);
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 512 {
            g.clear();
        }
        g.insert(key, result.clone());
    }
    result
}

fn path_size_inner(path: &Path) -> (AppSize, Option<i64>, Option<String>) {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            let mtime = Some(meta_mtime_ms(&meta));
            if meta.file_type().is_symlink() {
                return (
                    AppSize {
                        allocated_bytes: 0,
                        logical_bytes: 0,
                        files: 0,
                        size_known: true,
                    },
                    mtime,
                    Some("符号链接不跟随".to_string()),
                );
            }
            if meta.is_dir() {
                let summary = summarize_dir_fast(path);
                if summary.error.is_some() {
                    return (
                        AppSize {
                            allocated_bytes: 0,
                            logical_bytes: 0,
                            files: summary.size.files,
                            size_known: false,
                        },
                        mtime,
                        summary.error,
                    );
                }
                return (
                    AppSize {
                        allocated_bytes: summary.size.allocated_bytes,
                        logical_bytes: summary.size.logical_bytes,
                        files: summary.size.files + summary.size.symlinks,
                        size_known: true,
                    },
                    summary.newest_mtime_ms.or(mtime),
                    None,
                );
            }
            if meta.is_file() {
                let s = stat_file(path);
                return (
                    AppSize {
                        allocated_bytes: s.map(|x| x.allocated_bytes).unwrap_or(0),
                        logical_bytes: s.map(|x| x.logical_bytes).unwrap_or(0),
                        files: 1,
                        size_known: s.is_some(),
                    },
                    mtime,
                    None,
                );
            }
            (
                AppSize {
                    allocated_bytes: 0,
                    logical_bytes: 0,
                    files: 0,
                    size_known: true,
                },
                mtime,
                Some("非常规文件".to_string()),
            )
        }
        Err(e) => (
            AppSize {
                allocated_bytes: 0,
                logical_bytes: 0,
                files: 0,
                size_known: false,
            },
            None,
            Some(e.to_string()),
        ),
    }
}

fn app_source(
    bundle: &Path,
    bundle_id: Option<&str>,
    is_system: bool,
    meta: &BundleMeta,
    input: &DiscoverInput<'_>,
) -> (String, Option<String>, bool) {
    let has_mas = bundle.join("Contents/_MASReceipt/receipt").is_file();
    if is_system {
        return ("system".to_string(), None, has_mas);
    }
    if has_mas {
        return ("app_store".to_string(), None, true);
    }
    let slug = slugify(&meta.display_name);
    let compact = compact_name(&meta.display_name);
    for room in input.caskroom_dirs {
        if let Ok(rd) = fs::read_dir(room) {
            for entry in rd.flatten() {
                let token = entry.file_name().to_string_lossy().to_string();
                if slug.is_empty() {
                    break;
                }
                if slugify(&token) == slug || compact_name(&token) == compact {
                    return (
                        "homebrew".to_string(),
                        Some(format!("{} ({})", token, room.display())),
                        has_mas,
                    );
                }
            }
        }
    }
    if let Some(bid) = bundle_id {
        if input
            .pkg_receipts
            .iter()
            .any(|p| p.eq_ignore_ascii_case(bid))
        {
            return ("pkg".to_string(), Some(bid.to_string()), has_mas);
        }
    }
    ("unknown".to_string(), None, has_mas)
}

fn scan_root_for_bundles(root: &Path, out: &mut Vec<PathBuf>, errors: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for entry in entries {
        let Ok(meta) = fs::symlink_metadata(&entry) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let name = entry
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if name.to_ascii_lowercase().ends_with(".app") {
            out.push(entry);
            continue;
        }
        // One nested level (Utilities, vendor folders) without following links.
        if let Ok(rd2) = fs::read_dir(&entry) {
            let mut children: Vec<PathBuf> = rd2.flatten().map(|e| e.path()).collect();
            children.sort();
            for child in children {
                let cname = child
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !cname.to_ascii_lowercase().ends_with(".app") {
                    continue;
                }
                let Ok(cm) = fs::symlink_metadata(&child) else {
                    continue;
                };
                if cm.is_dir() {
                    out.push(child);
                } else if cm.file_type().is_symlink() {
                    errors.push(format!("跳过符号链接应用：{}", child.display()));
                }
            }
        }
    }
}

fn is_system_bundle_path(path: &Path, bundle_id: Option<&str>) -> bool {
    let p = path.to_string_lossy();
    if p.starts_with("/System/") {
        return true;
    }
    bundle_id
        .map(|b| b.eq_ignore_ascii_case("com.apple.Safari") || b.starts_with("com.apple."))
        .unwrap_or(false)
}

fn build_app_info(
    bundle: &Path,
    from_system_dir: bool,
    input: &DiscoverInput<'_>,
    self_canon: Option<&Path>,
) -> AppInfo {
    let meta = read_bundle_meta(bundle);
    let canon = fs::canonicalize(bundle).unwrap_or_else(|_| bundle.to_path_buf());
    let path_str = canon.to_string_lossy().into_owned();
    let bundle_id = meta.bundle_id.clone();
    let is_system = from_system_dir || is_system_bundle_path(&canon, bundle_id.as_deref());
    let is_self = bundle_id
        .as_deref()
        .map(|b| b.eq_ignore_ascii_case("com.mengmian.agentgate"))
        .unwrap_or(false)
        || self_canon.map(|p| p == canon).unwrap_or(false);

    let is_running = input.running.iter().any(|r| {
        if let (Some(rb), Some(b)) = (r.bundle_id.as_deref(), bundle_id.as_deref()) {
            if rb.eq_ignore_ascii_case(b) {
                return true;
            }
        }
        if let Some(rp) = r.path.as_deref() {
            let rp = Path::new(rp);
            if rp == canon || rp.starts_with(&canon) {
                return true;
            }
        }
        false
    });

    let (size_summary, _mtime_ms, _) = path_size(&canon);
    let mut size = size_summary;
    size.size_known = size.size_known && fs::symlink_metadata(&canon).is_ok();

    let sig = if input.probe_tools && !is_system {
        probe_signature(input.home, &canon)
    } else {
        SignatureInfo::default()
    };

    let (source, source_detail, has_mas_receipt) =
        app_source(&canon, bundle_id.as_deref(), is_system, &meta, input);
    let official_reasons = official_reasons_for(&canon);
    let official_uninstall = !official_reasons.is_empty();
    let safe_bundle_id = bundle_id.clone();
    let policy_protected = input.policy.user_protection_reason(&canon).or_else(|| {
        input
            .policy
            .user_app_protected_reason(safe_bundle_id.as_deref())
    });
    let protected = policy_protected.is_some();
    let protected_reason = policy_protected;

    let mut blocked_reasons: Vec<String> = Vec::new();
    if is_system {
        blocked_reasons.push("system".to_string());
    }
    if is_self {
        blocked_reasons.push("self".to_string());
    }
    if protected {
        blocked_reasons.push("protected".to_string());
    }
    if meta.incomplete || bundle_id.is_none() {
        blocked_reasons.push("incomplete_bundle".to_string());
    }
    if official_uninstall {
        blocked_reasons.push("official_uninstaller".to_string());
    }
    if input.running_known && is_running {
        blocked_reasons.push("running".to_string());
    }
    let parent_writable = writable_dir(canon.parent().unwrap_or(&canon));
    if !parent_writable {
        blocked_reasons.push("permission".to_string());
    }
    let uninstallable = blocked_reasons.is_empty();

    AppInfo {
        id: fnv1a_hex(&["app", &path_str]),
        name: meta.name,
        bundle_id: bundle_id.clone(),
        version: meta.version,
        build_version: meta.build_version,
        path: path_str,
        bundle_dir: bundle
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        is_system,
        is_self,
        is_running,
        running_known: input.running_known,
        size,
        signed: sig.signed,
        team_id: sig.team_id,
        signer: sig.signer,
        source,
        source_detail,
        last_used_ms: None,
        official_uninstall,
        official_reasons,
        incomplete_bundle: meta.incomplete || bundle_id.is_none(),
        has_mas_receipt,
        sensitive: is_sensitive_bundle(bundle_id.as_deref()),
        protected,
        protected_reason,
        blocked_reasons: blocked_reasons.clone(),
        uninstallable,
        batch_eligible: uninstallable,
        same_bundle_copies: Vec::new(),
        evidence_state: ApplicationEvidenceState::Discovered,
    }
}

#[cfg(unix)]
fn writable_dir(dir: &Path) -> bool {
    rustix::fs::access(dir, rustix::fs::Access::WRITE_OK).is_ok()
}

#[cfg(not(unix))]
fn writable_dir(_dir: &Path) -> bool {
    true
}

fn parallel_map<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if items.is_empty() {
        return Vec::new();
    }
    let workers = workers.max(1).min(items.len());
    if workers == 1 {
        return items.iter().map(&f).collect();
    }
    // Dynamic work-stealing index: large bundles (e.g. Xcode) must not pin
    // an entire contiguous chunk and leave other workers idle.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let consumer = crate::access::current_consumer();
    let proc_ctx = crate::proc::capture_context();
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let f = &f;
        let next = &next;
        let mut handles = Vec::new();
        for _ in 0..workers {
            let proc_ctx = proc_ctx.clone();
            handles.push(scope.spawn(move || {
                crate::access::with_consumer(consumer, || {
                    crate::proc::with_process_context(proc_ctx, || {
                        let mut local: Vec<(usize, R)> = Vec::new();
                        loop {
                            let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if idx >= items.len() {
                                break;
                            }
                            local.push((idx, f(&items[idx])));
                        }
                        local
                    })
                })
            }));
        }
        for handle in handles {
            if let Ok(results) = handle.join() {
                for (idx, value) in results {
                    out[idx] = Some(value);
                }
            }
        }
    });
    out.into_iter().flatten().collect()
}

/// Discover installed applications in `/Applications`, `~/Applications`, the
/// user configured extra directories and (read-only) system application
/// directories. No Spotlight dependency; symlinked bundles are skipped.
pub fn discover_apps(input: &DiscoverInput<'_>) -> AppDiscovery {
    let mut roots: Vec<(PathBuf, bool)> = Vec::new();
    roots.push((input.home.join("Applications"), false));
    roots.push((
        input
            .apps_dir
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/Applications")),
        false,
    ));
    for d in input.extra_dirs {
        roots.push((d.clone(), false));
    }
    if input.include_system {
        roots.push((
            input
                .system_dir
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("/System/Applications")),
            true,
        ));
    }
    let mut errors: Vec<String> = Vec::new();
    let mut bundles: Vec<(PathBuf, bool)> = Vec::new();
    let mut seen_roots: HashSet<PathBuf> = HashSet::new();
    for (root, from_system) in roots {
        let canon = match fs::canonicalize(&root) {
            Ok(c) => c,
            Err(_) => continue,
        };
        if !seen_roots.insert(canon.clone()) {
            continue;
        }
        let mut found: Vec<PathBuf> = Vec::new();
        scan_root_for_bundles(&canon, &mut found, &mut errors);
        for b in found {
            bundles.push((b, from_system));
        }
    }
    // De-duplicate by canonical bundle path.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    bundles.retain(|(b, _)| {
        let c = fs::canonicalize(b).unwrap_or_else(|_| b.clone());
        seen.insert(c)
    });
    let self_canon = input.self_path.and_then(|p| fs::canonicalize(p).ok());
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(6, 10))
        .unwrap_or(8);
    let mut apps = parallel_map(&bundles, workers, |(bundle, from_system)| {
        build_app_info(bundle, *from_system, input, self_canon.as_deref())
    });

    // Same-bundle copies and duplicate-id metadata.
    let mut by_bid: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for app in &apps {
        if let Some(bid) = app.bundle_id.as_ref() {
            by_bid
                .entry(bid.to_ascii_lowercase())
                .or_default()
                .push(app.path.clone());
        }
    }
    for app in &mut apps {
        if let Some(bid) = app.bundle_id.as_ref() {
            if let Some(paths) = by_bid.get(&bid.to_ascii_lowercase()) {
                if paths.len() > 1 {
                    app.same_bundle_copies =
                        paths.iter().filter(|p| *p != &app.path).cloned().collect();
                    // Same bundle id copies share data; bundles stay
                    // individually inspectable (and individually removable)
                    // but default batch is disabled until the user reviews
                    // the shared-data warning in the association scan.
                    app.batch_eligible = false;
                }
            }
        }
    }
    for app in &mut apps {
        app.evidence_state = evidence_state_for(app, input.probe_tools);
    }
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    AppDiscovery {
        apps,
        errors,
        scanned_at_ms: crate::util::now_ms(),
        running_known: input.running_known,
    }
}

// ---------------------------------------------------------------------------
// Association scanning
// ---------------------------------------------------------------------------

pub struct AssociationInput<'a> {
    pub app: &'a AppInfo,
    pub home: &'a Path,
    pub installed: &'a [AppInfo],
    pub app_groups: &'a [String],
    pub group_claims: &'a HashMap<String, Vec<String>>,
    pub claims_complete: bool,
    pub running_known: bool,
    pub running: &'a [RunningApp],
    pub policy: &'a ProtectionPolicy,
    pub scan_system_level: bool,
}

#[allow(clippy::too_many_arguments)]
fn item_from_path(
    path: &Path,
    category: &str,
    evidence: &str,
    confidence: &str,
    tier: &str,
    risk: &str,
    reason: &str,
    notes: Vec<String>,
) -> AssociationItem {
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let path_str = path.to_string_lossy().into_owned();
    let mut item = AssociationItem {
        id: fnv1a_hex(&["assoc", &path_str, category]),
        path: path_str,
        label,
        category: category.to_string(),
        evidence: evidence.to_string(),
        confidence: confidence.to_string(),
        tier: tier.to_string(),
        kind: "file".to_string(),
        risk: risk.to_string(),
        size_known: true,
        accessible: true,
        allocated_bytes: 0,
        logical_bytes: 0,
        files: 0,
        mtime_ms: None,
        selectable: true,
        default_selected_deep: false,
        batch_allowed: false,
        shared: false,
        shared_reasons: Vec::new(),
        protected: false,
        protected_reason: None,
        system_level: false,
        reason: reason.to_string(),
        notes,
    };
    let meta = fs::symlink_metadata(path);
    match meta {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                item.accessible = false;
                item.selectable = false;
                item.reason = "symlink_skipped".to_string();
                return item;
            }
            if meta.is_dir() {
                item.kind = "dir".to_string();
                let summary = summarize_dir_fast(path);
                item.files = summary.size.files + summary.size.symlinks;
                item.mtime_ms = summary.newest_mtime_ms.or(Some(meta_mtime_ms(&meta)));
                if summary.error.is_some() {
                    item.size_known = false;
                    item.accessible = false;
                    item.selectable = false;
                    item.reason = "permission_denied".to_string();
                } else {
                    item.allocated_bytes = summary.size.allocated_bytes;
                    item.logical_bytes = summary.size.logical_bytes;
                }
            } else if meta.is_file() {
                item.mtime_ms = Some(meta_mtime_ms(&meta));
                if let Some(s) = stat_file(path) {
                    item.allocated_bytes = s.allocated_bytes;
                    item.logical_bytes = s.logical_bytes;
                    item.files = 1;
                } else {
                    item.size_known = false;
                }
            } else {
                item.accessible = false;
                item.selectable = false;
                item.reason = "unsupported_kind".to_string();
            }
        }
        Err(e) => {
            item.accessible = false;
            item.selectable = false;
            item.size_known = false;
            item.reason = if e.kind() == std::io::ErrorKind::PermissionDenied {
                "permission_denied".to_string()
            } else {
                "unreadable".to_string()
            };
        }
    }
    item
}

fn parse_agent_plist(path: &Path) -> Option<AgentPlist> {
    let value = read_plist(path).ok()?;
    let label = value.get_str("Label").map(|s| s.trim().to_string());
    let program = value
        .get_str("Program")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            value
                .get("ProgramArguments")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let run_at_load = value.get("RunAtLoad").and_then(|v| v.as_bool());
    Some(AgentPlist {
        label,
        program,
        run_at_load,
    })
}

/// Parsed launchd property list fields used by association/leftover/startup.
#[derive(Debug, Clone)]
pub struct AgentPlist {
    pub label: Option<String>,
    pub program: Option<String>,
    pub run_at_load: Option<bool>,
}

/// Extract the outermost `.app` bundle path from a program path, if any.
pub fn bundle_from_program_path(program: &str) -> Option<PathBuf> {
    if !program.starts_with('/') {
        return None;
    }
    let mut cur = PathBuf::new();
    for comp in Path::new(program).components() {
        cur.push(comp.as_os_str());
        let name = cur
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase());
        if let Some(n) = name {
            if n.ends_with(".app") {
                return Some(cur);
            }
        }
    }
    None
}

fn system_library_associations(
    input: &AssociationInput<'_>,
    matched: &mut HashSet<String>,
    out: &mut Vec<AssociationItem>,
) {
    if !input.scan_system_level {
        return;
    }
    let Some(bid) = input.app.bundle_id.as_deref() else {
        return;
    };
    if !is_reverse_dns(bid) {
        return;
    }
    let lib = PathBuf::from("/Library");
    let candidates: Vec<(PathBuf, &str, &str, &str, &str, String)> = vec![
        (
            lib.join("Application Support").join(bid),
            "app_support",
            "exact_bundle_id",
            "D",
            "high",
            "系统级应用数据（需要管理员权限，跳过）".to_string(),
        ),
        (
            lib.join("Caches").join(bid),
            "cache",
            "exact_bundle_id",
            "A",
            "low",
            "系统级缓存（需要管理员权限，跳过）".to_string(),
        ),
        (
            lib.join("Preferences").join(format!("{bid}.plist")),
            "preferences",
            "exact_bundle_id",
            "D",
            "medium",
            "系统级偏好设置（需要管理员权限，跳过）".to_string(),
        ),
    ];
    for (path, category, evidence, tier, risk, reason) in candidates {
        if fs::symlink_metadata(&path).is_err() {
            continue;
        }
        let mut item = item_from_path(
            &path,
            category,
            evidence,
            "certain",
            tier,
            risk,
            &reason,
            vec![],
        );
        item.system_level = true;
        item.selectable = false;
        item.default_selected_deep = false;
        let ps = path.to_string_lossy().into_owned();
        matched.insert(ps);
        out.push(item);
    }
    for (dir, kind_label) in [
        (lib.join("LaunchAgents"), "launch_agent"),
        (lib.join("LaunchDaemons"), "launch_daemon"),
    ] {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().map(|e| e != "plist").unwrap_or(true) {
                continue;
            }
            let Some(plist) = parse_agent_plist(&p) else {
                continue;
            };
            let program_in_bundle = plist
                .program
                .as_deref()
                .map(|prog| {
                    bundle_from_program_path(prog)
                        .map(|b| {
                            fs::canonicalize(&b).unwrap_or(b)
                                == fs::canonicalize(&input.app.path)
                                    .unwrap_or_else(|_| PathBuf::from(&input.app.path))
                        })
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            let label_match = plist
                .label
                .as_deref()
                .map(|l| {
                    l.eq_ignore_ascii_case(bid)
                        || l.to_ascii_lowercase()
                            .starts_with(&format!("{}.", bid.to_ascii_lowercase()))
                })
                .unwrap_or(false);
            if !program_in_bundle && !label_match {
                continue;
            }
            let evidence = if program_in_bundle {
                "launch_agent_program"
            } else {
                "strong_label"
            };
            let ps = p.to_string_lossy().into_owned();
            if !matched.insert(ps) {
                continue;
            }
            let mut item = item_from_path(
                &p,
                kind_label,
                evidence,
                if program_in_bundle {
                    "certain"
                } else {
                    "likely"
                },
                "D",
                "medium",
                "系统级启动配置（只读展示，需要管理员权限）",
                vec![format!("label={}", plist.label.clone().unwrap_or_default())],
            );
            item.system_level = true;
            item.selectable = false;
            item.default_selected_deep = false;
            out.push(item);
        }
    }
}

/// Scan application-associated files for one application using the
/// ownership evidence model. Never follows symlinks; unreadable containers
/// are listed as inaccessible and never selectable.
pub fn scan_associations(input: &AssociationInput<'_>) -> AssociationScan {
    let app = input.app;
    let lib = input.home.join("Library");
    let mut items: Vec<AssociationItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut matched: HashSet<String> = HashSet::new();

    let app_is_running = input.running_known
        && input.running.iter().any(|r| {
            if let (Some(rb), Some(b)) = (r.bundle_id.as_deref(), app.bundle_id.as_deref()) {
                if rb.eq_ignore_ascii_case(b) {
                    return true;
                }
            }
            r.path
                .as_deref()
                .map(|p| Path::new(p).starts_with(Path::new(&app.path)))
                .unwrap_or(false)
        });

    let Some(bid) = app.bundle_id.as_deref().filter(|b| is_reverse_dns(b)) else {
        warnings.push("应用缺少有效的 Bundle ID，无法精确识别关联文件".to_string());
        return AssociationScan {
            app_id: app.id.clone(),
            app_path: app.path.clone(),
            app_running: app_is_running,
            running_known: input.running_known,
            scanned_at_ms: crate::util::now_ms(),
            items,
            warnings,
            group_claims_complete: input.claims_complete,
        };
    };

    // 1) L1 exact bundle-id named paths under ~/Library.
    let exact_dirs: &[(&str, &str, &str, &str, &str, &str, bool)] = &[
        (
            "Caches",
            "cache",
            "exact_bundle_id",
            "certain",
            "A",
            "low",
            true,
        ),
        (
            "Logs",
            "logs",
            "exact_bundle_id",
            "certain",
            "A",
            "low",
            true,
        ),
        (
            "HTTPStorages",
            "http_storages",
            "exact_bundle_id",
            "certain",
            "A",
            "low",
            true,
        ),
        (
            "WebKit",
            "webkit",
            "exact_bundle_id",
            "certain",
            "D",
            "medium",
            false,
        ),
        (
            "Application Support",
            "app_support",
            "exact_bundle_id",
            "certain",
            "D",
            "high",
            false,
        ),
        (
            "Application Scripts",
            "app_scripts",
            "exact_bundle_id",
            "certain",
            "D",
            "medium",
            false,
        ),
    ];
    for (dir, category, evidence, confidence, tier, risk, deep) in exact_dirs {
        let path = lib.join(dir).join(bid);
        if fs::symlink_metadata(&path).is_err() {
            continue;
        }
        let mut item = item_from_path(
            &path,
            category,
            evidence,
            confidence,
            tier,
            risk,
            "exact_bundle_id",
            vec![],
        );
        item.default_selected_deep = *deep;
        item.batch_allowed = *deep;
        if matched.insert(item.path.clone()) {
            items.push(item);
        }
    }
    // Preference plist
    for (file_name, category) in [
        (format!("{bid}.plist"), "preferences"),
        (format!("{bid}.savedState"), "saved_state"),
    ] {
        let base = if category == "preferences" {
            lib.join("Preferences")
        } else {
            lib.join("Saved Application State")
        };
        let path = base.join(&file_name);
        if fs::symlink_metadata(&path).is_err() {
            continue;
        }
        let item = item_from_path(
            &path,
            category,
            "exact_bundle_id",
            "certain",
            "D",
            "medium",
            "exact_bundle_id",
            vec![],
        );
        if matched.insert(item.path.clone()) {
            items.push(item);
        }
    }

    // 2) Containers with metadata verification.
    let container = lib.join("Containers").join(bid);
    if fs::symlink_metadata(&container).is_err() {
        // absent
    } else {
        let meta_path = container.join(".com.apple.containermanagerd.metadata.plist");
        let mut evidence = "container_name_only";
        let mut confidence = "likely";
        let mut notes = vec![];
        match read_plist(&meta_path) {
            Ok(v) => {
                let id = v.get_str("MCMMetadataIdentifier");
                if id == Some(bid) {
                    evidence = "container_metadata";
                    confidence = "certain";
                } else if let Some(other) = id {
                    notes.push(format!("容器元数据标识为 {other}，与目录名不一致"));
                } else {
                    notes.push("容器元数据缺少标识".to_string());
                }
            }
            Err(_) => notes.push("未能读取容器元数据".to_string()),
        }
        let item = item_from_path(
            &container,
            "container",
            evidence,
            confidence,
            "D",
            "high",
            "container_data",
            notes,
        );
        if !item.accessible {
            warnings.push(format!("容器目录不可访问：{}", container.display()));
        }
        if matched.insert(item.path.clone()) {
            items.push(item);
        }
    }

    // 3) Group Containers (only via app entitlements, exclusive claim required).
    for group in input.app_groups {
        if !is_reverse_dns(group) {
            continue;
        }
        let path = lib.join("Group Containers").join(group);
        if fs::symlink_metadata(&path).is_err() {
            continue;
        }
        let mut item = item_from_path(
            &path,
            "group_container",
            "app_group_entitlement",
            "certain",
            "D",
            "high",
            "group_container",
            vec![],
        );
        let other_claimants: Vec<String> = input
            .group_claims
            .get(group)
            .map(|ids| {
                ids.iter()
                    .filter(|id| !id.eq_ignore_ascii_case(bid))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if !other_claimants.is_empty() {
            item.shared = true;
            item.shared_reasons = vec![format!(
                "其他已安装应用也声明该 App Group：{}",
                other_claimants.join(", ")
            )];
            item.selectable = false;
            item.evidence = "shared".to_string();
            item.reason = "shared_container".to_string();
        } else if !input.claims_complete {
            item.shared = true;
            item.shared_reasons = vec!["无法确认其他已安装应用是否声明该 App Group".to_string()];
            item.selectable = false;
            item.evidence = "shared".to_string();
            item.reason = "shared_uncertain".to_string();
        }
        if matched.insert(item.path.clone()) {
            items.push(item);
        }
    }

    // Also flag exact-name containers shared between same-bundle copies.
    if !app.same_bundle_copies.is_empty() {
        for item in &mut items {
            if !app.same_bundle_copies.is_empty()
                && matches!(
                    item.category.as_str(),
                    "preferences"
                        | "app_support"
                        | "container"
                        | "saved_state"
                        | "webkit"
                        | "app_scripts"
                        | "group_container"
                )
            {
                item.shared = true;
                item.shared_reasons.push(format!(
                    "存在其他同 Bundle ID 副本（{}），数据可能共享",
                    app.same_bundle_copies.join(", ")
                ));
                // L1 container data with multiple copies is not auto-selected
                // and requires per-item confirmation; exact caches remain safe.
                if !matches!(item.category.as_str(), "cache" | "logs" | "http_storages") {
                    item.default_selected_deep = false;
                    item.batch_allowed = false;
                }
            }
        }
    }

    // 4) User LaunchAgents: Program inside bundle -> L1; Label prefix -> L2.
    if let Ok(rd) = fs::read_dir(lib.join("LaunchAgents")) {
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        let app_canon = fs::canonicalize(&app.path).unwrap_or_else(|_| PathBuf::from(&app.path));
        for path in entries {
            if path.extension().map(|e| e != "plist").unwrap_or(true) {
                continue;
            }
            let Some(plist) = parse_agent_plist(&path) else {
                continue;
            };
            let program_in_bundle = plist
                .program
                .as_deref()
                .map(|prog| {
                    bundle_from_program_path(prog)
                        .map(|b| fs::canonicalize(&b).unwrap_or(b) == app_canon)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            let label_match = plist
                .label
                .as_deref()
                .map(|l| {
                    let ll = l.to_ascii_lowercase();
                    ll == bid.to_ascii_lowercase()
                        || ll.starts_with(&format!("{}.", bid.to_ascii_lowercase()))
                })
                .unwrap_or(false);
            if !program_in_bundle && !label_match {
                continue;
            }
            let (evidence, confidence) = if program_in_bundle {
                ("launch_agent_program", "certain")
            } else {
                ("strong_label", "likely")
            };
            let notes = vec![
                format!("label={}", plist.label.clone().unwrap_or_default()),
                "移出 plist 不会停止已加载的后台服务；需用户自行退出登录或处理服务".to_string(),
            ];
            let mut item = item_from_path(
                &path,
                "launch_agent",
                evidence,
                confidence,
                "D",
                "medium",
                "launch_agent",
                notes,
            );
            item.batch_allowed = false;
            if matched.insert(item.path.clone()) {
                items.push(item);
            }
        }
    }

    // 5) /Library system-level items (read-only, admin required).
    system_library_associations(input, &mut matched, &mut items);

    // 6) L3 name-similarity heuristic (max 50, never default, never batch).
    let name_candidates = [app.name.clone(), app_path_stem(&app.path)];
    let compact_names: Vec<String> = name_candidates
        .iter()
        .map(|n| compact_name(n))
        .filter(|n| n.len() >= 4 && !GENERIC_HEURISTIC_WORDS.contains(&n.as_str()))
        .collect();
    if !compact_names.is_empty() {
        let mut added = 0usize;
        'outer: for (dir, category) in [
            (lib.join("Application Support"), "app_support"),
            (lib.join("Caches"), "cache"),
            (lib.join("Logs"), "logs"),
            (lib.join("Preferences"), "preferences"),
        ] {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                if added >= 50 {
                    break 'outer;
                }
                let Some(fname) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
                    continue;
                };
                if fname.starts_with('.') {
                    continue;
                }
                let stem = if category == "preferences" {
                    fname.strip_suffix(".plist").unwrap_or(&fname).to_string()
                } else {
                    fname.clone()
                };
                // Never fuzzy-match reverse-DNS names (belong to other apps
                // or were handled exactly above).
                if is_reverse_dns(&stem) || stem.to_ascii_lowercase().starts_with("group.") {
                    continue;
                }
                let compact = compact_name(&stem);
                if compact.len() < 4 || !compact_names.iter().any(|n| compact.contains(n)) {
                    continue;
                }
                let ps = path.to_string_lossy().into_owned();
                if matched.contains(&ps) {
                    continue;
                }
                let mut item = item_from_path(
                    &path,
                    category,
                    "heuristic",
                    "heuristic",
                    "D",
                    "high",
                    "name_similarity_only",
                    vec!["仅名称相似，未找到归属证据（建议保留）".to_string()],
                );
                item.default_selected_deep = false;
                item.batch_allowed = false;
                // Name similarity alone is never sufficient authorization to
                // delete: keep the item as read-only evidence even if the user
                // tries to select it manually.
                item.selectable = false;
                if matched.insert(item.path.clone()) {
                    items.push(item);
                    added += 1;
                }
            }
        }
    }

    // Protection policy + running app + sensitive app adjustments.
    for item in &mut items {
        let path = Path::new(&item.path);
        if let Some(reason) = input.policy.user_protection_reason(path) {
            item.protected = true;
            item.protected_reason = Some(reason);
            item.selectable = false;
            item.default_selected_deep = false;
            item.batch_allowed = false;
        } else if input.policy.is_excluded(path) {
            item.selectable = false;
            item.reason = "excluded".to_string();
            item.default_selected_deep = false;
            item.batch_allowed = false;
        }
        if item.system_level {
            item.selectable = false;
            item.default_selected_deep = false;
            item.batch_allowed = false;
        }
        if app_is_running && item.selectable {
            item.default_selected_deep = false;
            item.batch_allowed = false;
            item.notes
                .push("应用正在运行：请先退出应用后再清理相关文件".to_string());
        }
        if app.sensitive && item.tier == "D" {
            item.notes
                .push("敏感应用（密码/凭据类）：相关数据不会自动勾选".to_string());
        }
    }

    // Sort: deep-default first, then by size desc, then path.
    items.sort_by(|a, b| {
        b.default_selected_deep
            .cmp(&a.default_selected_deep)
            .then_with(|| a.system_level.cmp(&b.system_level))
            .then_with(|| b.allocated_bytes.cmp(&a.allocated_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    AssociationScan {
        app_id: app.id.clone(),
        app_path: app.path.clone(),
        app_running: app_is_running,
        running_known: input.running_known,
        scanned_at_ms: crate::util::now_ms(),
        items,
        warnings,
        group_claims_complete: input.claims_complete,
    }
}

fn app_path_stem(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".app").to_string())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Leftover scanning
// ---------------------------------------------------------------------------

pub struct LeftoverInput<'a> {
    pub home: &'a Path,
    pub installed_bundle_ids: &'a HashSet<String>,
    pub policy: &'a ProtectionPolicy,
}

const MAX_LEFTOVERS: usize = 500;

#[allow(clippy::too_many_arguments)]
fn looks_like_app_owned_name(name: &str, installed: &HashSet<String>) -> bool {
    let lower = name.to_ascii_lowercase();
    if !is_reverse_dns(name) {
        return false;
    }
    if lower.starts_with("com.apple.") || lower.starts_with("group.") || lower.starts_with("apple.")
    {
        return false;
    }
    if installed.contains(&lower) {
        return false;
    }
    // Known system/framework prefixes that are not applications.
    const SYSTEM_PREFIXES: &[&str] = &[
        "com.apple",
        "org.cups",
        "com.microsoft.autoupdate",
        "com.docker.vmnetd",
    ];
    !SYSTEM_PREFIXES.iter().any(|p| lower == *p)
}

fn leftover_item_from_source(
    source: &dyn InventorySource,
    path: &Path,
    category: &str,
    evidence: &str,
    confidence: &str,
    risk: &str,
    system_level: bool,
    reason: &str,
    notes: Vec<String>,
) -> LeftoverItem {
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let path_str = path.to_string_lossy().into_owned();
    let facts = source.summary(path);
    let mut item = LeftoverItem {
        id: fnv1a_hex(&["leftover", &path_str]),
        path: path_str,
        label,
        category: category.to_string(),
        evidence: evidence.to_string(),
        confidence: confidence.to_string(),
        risk: risk.to_string(),
        kind: if facts.kind.is_empty() { "file".to_string() } else { facts.kind.clone() },
        size_known: facts.size_known,
        accessible: facts.accessible,
        allocated_bytes: facts.allocated_bytes,
        logical_bytes: facts.logical_bytes,
        files: facts.files,
        mtime_ms: facts.mtime_ms,
        selectable: facts.accessible && facts.kind != "symlink",
        shared: false,
        protected: false,
        protected_reason: None,
        system_level,
        reason: reason.to_string(),
        notes,
    };
    if !item.accessible {
        item.selectable = false;
        if let Some(err) = facts.error {
            if err != "symlink" && item.reason != "app_not_found" {
                item.reason = "permission_denied".to_string();
            }
        }
    }
    if system_level {
        item.selectable = false;
    }
    item
}

fn orphan_launch_item(
    source: &dyn InventorySource,
    plist_path: &Path,
    plist: &AgentPlist,
    system_level: bool,
    installed: &HashSet<String>,
) -> Option<LeftoverItem> {
    if let Some(label) = plist.label.as_deref() {
        if label.to_ascii_lowercase().starts_with("com.apple.") {
            return None;
        }
    }
    let mut orphan_reasons: Vec<String> = Vec::new();
    if let Some(prog) = plist.program.as_deref() {
        if let Some(bundle) = bundle_from_program_path(prog) {
            let f = source.summary(&bundle);
            if f.kind.is_empty() && f.error.as_deref() != Some("out_of_scope") && f.error.as_deref() != Some("not_in_inventory") {
                orphan_reasons.push(format!("宿主应用不存在：{}", bundle.display()));
            }
        } else if {
            let f = source.summary(Path::new(prog));
            f.kind.is_empty() && f.error.as_deref() != Some("out_of_scope") && f.error.as_deref() != Some("not_in_inventory")
        } {
            orphan_reasons.push(format!("程序路径不存在：{prog}"));
        }
    }
    if let Some(label) = plist.label.as_deref() {
        let lower = label.to_ascii_lowercase();
        if is_reverse_dns(&lower) && !installed.contains(&lower) {
            // Label looks like a bundle id and no installed app owns it.
            if !orphan_reasons.iter().any(|r| r.contains("宿主应用不存在")) {
                orphan_reasons.push(format!("未找到对应应用：{label}"));
            }
        }
    }
    if orphan_reasons.is_empty() {
        return None;
    }
    let category = if system_level {
        "launch_daemon_orphan"
    } else {
        "launch_agent_orphan"
    };
    let evidence = if system_level {
        "orphan_launch_daemon"
    } else {
        "orphan_launch_agent"
    };
    let mut notes = orphan_reasons;
    notes.push("可能来自已卸载、被移动或位于未挂载卷的应用，请确认后再处理".to_string());
    notes.push(
        "移出 plist 不会停止已加载的后台服务；系统级条目需要管理员权限，仅只读展示".to_string(),
    );
    let mut item = leftover_item_from_source(
        source,
        plist_path,
        category,
        evidence,
        "likely",
        "medium",
        system_level,
        "orphan_launch_agent",
        notes,
    );
    if item.protected || system_level {
        item.selectable = false;
    }
    Some(item)
}

/// Scan for files/directories whose owning application is no longer
/// installed. Never scans user documents; never lists `group.*` containers;
/// every candidate is default-unselected and quarantined on cleanup.
pub fn scan_leftovers(input: &LeftoverInput<'_>) -> LeftoverScan {
    let source = FsInventorySource;
    scan_leftovers_with_source(input, &source)
}

/// Inventory-backed leftover discovery: all directory listings and size
/// summaries come from `source`; only container metadata plist content is
/// read for evidence.
pub fn scan_leftovers_with_source(
    input: &LeftoverInput<'_>,
    source: &dyn InventorySource,
) -> LeftoverScan {
    let lib = input.home.join("Library");
    let installed = input.installed_bundle_ids;
    let mut items: Vec<LeftoverItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut truncated = false;

    let exact_dirs: &[(&str, &str)] = &[
        ("Caches", "cache"),
        ("Logs", "logs"),
        ("HTTPStorages", "http_storages"),
        ("WebKit", "webkit"),
        ("Application Support", "app_support"),
        ("Application Scripts", "app_scripts"),
        ("Containers", "container"),
    ];
    for (dir, category) in exact_dirs {
        let Ok(entries) = source.list_dir(&lib.join(dir)) else {
            continue;
        };
        for entry in entries {
            let name = entry.name.clone();
            if name.starts_with('.') || !looks_like_app_owned_name(&name, installed) {
                continue;
            }
            let path = entry.path.clone();
            let ps = path.to_string_lossy().into_owned();
            if !seen.insert(ps.clone()) {
                continue;
            }
            let mut evidence = "exact_bundle_id";
            let mut notes = vec![
                "未找到对应已安装应用；可能来自已卸载、被移动或位于未挂载卷的应用".to_string(),
            ];
            if *category == "container" {
                let meta_path = path.join(".com.apple.containermanagerd.metadata.plist");
                if let Ok(v) = read_plist(&meta_path) {
                    if v.get_str("MCMMetadataIdentifier") == Some(name.as_str()) {
                        evidence = "container_metadata";
                        notes.push("容器元数据确认归属该 Bundle ID，但未找到对应应用".to_string());
                    }
                } else {
                    notes.push("未能读取容器元数据".to_string());
                }
            }
            let mut item = leftover_item_from_source(
                source,
                &path,
                category,
                evidence,
                "likely",
                "medium",
                false,
                "app_not_found",
                notes,
            );
            if !item.selectable && item.accessible && !item.protected && item.kind != "symlink" {
                item.selectable = true; // default-unselected but manually selectable
            }
            if item.protected || !item.accessible {
                item.selectable = false;
            }
            items.push(item);
        }
    }
    // Saved Application State
    if let Ok(entries) = source.list_dir(&lib.join("Saved Application State")) {
        for entry in entries {
            let name = entry.name.clone();
            let Some(stem) = name.strip_suffix(".savedState") else {
                continue;
            };
            if !looks_like_app_owned_name(stem, installed) {
                continue;
            }
            let path = entry.path.clone();
            let ps = path.to_string_lossy().into_owned();
            if !seen.insert(ps.clone()) {
                continue;
            }
            items.push(leftover_item_from_source(
                source,
                &path,
                "saved_state",
                "exact_bundle_id",
                "likely",
                "medium",
                false,
                "app_not_found",
                vec!["未找到对应已安装应用".to_string()],
            ));
        }
    }
    // Preferences plists (top-level only; ByHost variants are host-level and skipped)
    if let Ok(entries) = source.list_dir(&lib.join("Preferences")) {
        for entry in entries {
            let name = entry.name.clone();
            let Some(stem) = name.strip_suffix(".plist") else {
                continue;
            };
            if !looks_like_app_owned_name(stem, installed) {
                continue;
            }
            let path = entry.path.clone();
            let ps = path.to_string_lossy().into_owned();
            if !seen.insert(ps.clone()) {
                continue;
            }
            items.push(leftover_item_from_source(
                source,
                &path,
                "preferences",
                "exact_bundle_id",
                "likely",
                "medium",
                false,
                "app_not_found",
                vec!["未找到对应已安装应用；可能包含用户配置".to_string()],
            ));
        }
    }
    // LaunchAgents (user + /Library)
    for (dir, system_level) in [
        (lib.join("LaunchAgents"), false),
        (PathBuf::from("/Library/LaunchAgents"), true),
    ] {
        let Ok(entries) = source.list_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.path.clone();
            if path.extension().map(|e| e != "plist").unwrap_or(true) {
                continue;
            }
            let Some(plist) = parse_agent_plist(&path) else {
                warnings.push(format!("无法解析启动配置：{}", path.display()));
                continue;
            };
            if let Some(item) = orphan_launch_item(source, &path, &plist, system_level, installed) {
                let ps = item.path.clone();
                if seen.insert(ps) {
                    items.push(item);
                }
            }
        }
    }
    // LaunchDaemons (/Library only; system-level read-only)
    if let Ok(entries) = source.list_dir(Path::new("/Library/LaunchDaemons")) {
        for entry in entries {
            let path = entry.path.clone();
            if path.extension().map(|e| e != "plist").unwrap_or(true) {
                continue;
            }
            let Some(plist) = parse_agent_plist(&path) else {
                warnings.push(format!("无法解析启动配置：{}", path.display()));
                continue;
            };
            if let Some(item) = orphan_launch_item(source, &path, &plist, true, installed) {
                let ps = item.path.clone();
                if seen.insert(ps) {
                    items.push(item);
                }
            }
        }
    }

    // Protection + sorting.
    for item in &mut items {
        let path = Path::new(&item.path);
        if let Some(reason) = input.policy.user_protection_reason(path) {
            item.protected = true;
            item.protected_reason = Some(reason);
            item.selectable = false;
        } else if input.policy.is_excluded(path) {
            item.selectable = false;
        }
    }
    items.sort_by(|a, b| {
        a.system_level
            .cmp(&b.system_level)
            .then_with(|| b.allocated_bytes.cmp(&a.allocated_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });
    if items.len() > MAX_LEFTOVERS {
        items.truncate(MAX_LEFTOVERS);
        truncated = true;
    }
    LeftoverScan {
        items,
        scanned_at_ms: crate::util::now_ms(),
        warnings,
        truncated,
    }
}

pub fn installed_bundle_id_set(apps: &[AppInfo]) -> HashSet<String> {
    apps.iter()
        .filter_map(|a| a.bundle_id.as_ref().map(|b| b.to_ascii_lowercase()))
        .collect()
}

/// Read the plist value of a path (public helper for tests/diagnostics).
pub fn plist_value(path: &Path) -> Option<PlValue> {
    read_plist(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codesign_verbose_output() {
        let out = "Identifier=com.docker.docker\nFormat=app bundle with Mach-O thin\nAuthority=Developer ID Application: Docker Inc (9BNSXJN65R)\nAuthority=Apple Root CA\nTeamIdentifier=9BNSXJN65R\n";
        let info = parse_codesign_dv(out);
        assert_eq!(info.signed, Some(true));
        assert_eq!(info.team_id.as_deref(), Some("9BNSXJN65R"));
        assert_eq!(
            info.signer.as_deref(),
            Some("Developer ID Application: Docker Inc (9BNSXJN65R)")
        );
        let unsigned = parse_codesign_dv("code object is not signed at all\n");
        assert_eq!(unsigned.signed, Some(false));
    }

    #[test]
    fn bundle_from_program_path_finds_outer_bundle() {
        let p = "/Applications/Foo.app/Contents/Library/LaunchAgents/com.foo.agent";
        assert_eq!(
            bundle_from_program_path(p),
            Some(PathBuf::from("/Applications/Foo.app"))
        );
        assert_eq!(bundle_from_program_path("/usr/local/bin/foo"), None);
    }
}
