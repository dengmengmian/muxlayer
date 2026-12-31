//! R4 — declarative smart-cleanup rule table and collectors.
//!
//! Every rule is data-driven (stable id/version/tier/action/default policy)
//! and executed by a dedicated collector. All smart-cleanup items are moved to
//! the MuxLayer quarantine (recoverable, not counted as freed). Only
//! low-risk, clearly owned, regenerable cache items may be default-selected;
//! running applications and browsers are never default-selected and running
//! browsers are blocked until the user quits them. Unknown ownership is never
//! auto-selected. Never scans `/Library`, `/System`, `/tmp` (shared), user
//! documents, keychains, agent data or developer build directories.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::accounting::{stat_file, summarize_dir_cancellable_fast, summarize_dir_fast};
use crate::app::{
    is_browser_bundle, is_sensitive_bundle, scan_leftovers, AppInfo, LeftoverInput, RunningApp,
};
use crate::fileops::{capture_target, delete_confirmed_file, delete_confirmed_tree, PlanTarget};
use crate::platform::meta_mtime_ms;
use crate::protection::ProtectionPolicy;
use crate::types::{OutcomeStatus, ScanIdentity};
use crate::util::{fnv1a_hex, is_reverse_dns, now_ms};

pub const SMART_RULES_VERSION: &str = "r4.2026-12-29.1";
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleDef {
    pub id: &'static str,
    pub version: u32,
    pub category: &'static str,
    pub name_key: &'static str,
    pub tier: &'static str,
    /// `auto` (default-selected when guards allow) or `manual`.
    pub default_mode: &'static str,
    pub batch_allowed: bool,
    pub recoverable: bool,
    pub action: &'static str,
    pub min_age_days: u32,
    pub explanation_key: &'static str,
    pub platform: &'static str,
}

pub fn smart_rule_defs() -> &'static [RuleDef] {
    &[
        RuleDef {
            id: "smart.app_cache.v1",
            version: 1,
            category: "app_cache",
            name_key: "cleanup.smart.rule.appCache",
            tier: "A",
            default_mode: "auto",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.appCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.cache_generic.v1",
            version: 1,
            category: "cache_generic",
            name_key: "cleanup.smart.rule.genericCache",
            tier: "C",
            default_mode: "manual",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.genericCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.app_logs.v1",
            version: 1,
            category: "logs",
            name_key: "cleanup.smart.rule.appLogs",
            tier: "A",
            default_mode: "manual",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 7,
            explanation_key: "cleanup.smart.why.appLogs",
            platform: "macos",
        },
        RuleDef {
            id: "smart.crash_reports.v1",
            version: 1,
            category: "crash_reports",
            name_key: "cleanup.smart.rule.crashReports",
            tier: "D",
            default_mode: "manual",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 7,
            explanation_key: "cleanup.smart.why.crashReports",
            platform: "macos",
        },
        RuleDef {
            id: "smart.user_temp.files.v1",
            version: 1,
            category: "temp",
            name_key: "cleanup.smart.rule.tempFiles",
            tier: "D",
            default_mode: "manual",
            batch_allowed: false,
            recoverable: true,
            action: "quarantine",
            min_age_days: 7,
            explanation_key: "cleanup.smart.why.tempFiles",
            platform: "macos",
        },
        RuleDef {
            id: "smart.user_temp.dirs.v1",
            version: 1,
            category: "temp",
            name_key: "cleanup.smart.rule.tempDirs",
            tier: "D",
            default_mode: "manual",
            batch_allowed: false,
            recoverable: true,
            action: "quarantine",
            min_age_days: 30,
            explanation_key: "cleanup.smart.why.tempDirs",
            platform: "macos",
        },
        RuleDef {
            id: "smart.browser_cache.chrome.v1",
            version: 1,
            category: "browser_cache",
            name_key: "cleanup.smart.rule.browserChrome",
            tier: "A",
            default_mode: "auto",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.browserCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.browser_cache.chromium.v1",
            version: 1,
            category: "browser_cache",
            name_key: "cleanup.smart.rule.browserChromium",
            tier: "A",
            default_mode: "auto",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.browserCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.browser_cache.edge.v1",
            version: 1,
            category: "browser_cache",
            name_key: "cleanup.smart.rule.browserEdge",
            tier: "A",
            default_mode: "auto",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.browserCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.browser_cache.brave.v1",
            version: 1,
            category: "browser_cache",
            name_key: "cleanup.smart.rule.browserBrave",
            tier: "A",
            default_mode: "auto",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.browserCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.browser_cache.firefox.v1",
            version: 1,
            category: "browser_cache",
            name_key: "cleanup.smart.rule.browserFirefox",
            tier: "A",
            default_mode: "auto",
            batch_allowed: true,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.browserCache",
            platform: "macos",
        },
        RuleDef {
            id: "smart.installers.v1",
            version: 1,
            category: "installers",
            name_key: "cleanup.smart.rule.installers",
            tier: "C",
            default_mode: "manual",
            batch_allowed: false,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.installers",
            platform: "macos",
        },
        RuleDef {
            id: "smart.leftovers.v1",
            version: 1,
            category: "leftovers",
            name_key: "cleanup.smart.rule.leftovers",
            tier: "D",
            default_mode: "manual",
            batch_allowed: false,
            recoverable: true,
            action: "quarantine",
            min_age_days: 0,
            explanation_key: "cleanup.smart.why.leftovers",
            platform: "macos",
        },
    ]
}

pub fn rule_def(id: &str) -> Option<&'static RuleDef> {
    smart_rule_defs().iter().find(|r| r.id == id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartScope {
    pub temp: bool,
    pub app_cache: bool,
    pub cache_generic: bool,
    pub logs: bool,
    pub crash_reports: bool,
    pub browser_cache: bool,
    pub installers: bool,
    pub leftovers: bool,
}

impl Default for SmartScope {
    fn default() -> Self {
        Self {
            temp: true,
            app_cache: true,
            cache_generic: true,
            logs: true,
            crash_reports: true,
            browser_cache: true,
            installers: true,
            leftovers: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartItem {
    pub id: String,
    pub rule_id: String,
    pub rule_version: u32,
    pub category: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub tier: String,
    pub risk: String,
    pub evidence: String,
    pub confidence: String,
    pub default_selected: bool,
    pub batch_allowed: bool,
    pub selectable: bool,
    pub recoverable: bool,
    pub action: String,
    pub size_known: bool,
    pub accessible: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub mtime_ms: Option<i64>,
    #[serde(default)]
    pub scan_identity: Option<ScanIdentity>,
    pub reason: String,
    pub impact: String,
    pub guard: String,
    pub app_bundle_id: Option<String>,
    pub blocked: bool,
    pub blocked_reason: Option<String>,
    pub protected: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategorySummary {
    pub category: String,
    pub item_count: u32,
    pub selectable_count: u32,
    pub default_count: u32,
    pub default_bytes: u64,
    pub selectable_bytes: u64,
    pub total_bytes: u64,
    pub rule_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashInfo {
    pub path: String,
    pub exists: bool,
    pub size_known: bool,
    pub accessible: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartScan {
    pub scan_id: String,
    pub scanned_at_ms: i64,
    pub rules_version: String,
    pub items: Vec<SmartItem>,
    pub categories: Vec<CategorySummary>,
    pub warnings: Vec<String>,
    pub running_known: bool,
    pub protected_count: u32,
    pub inaccessible_count: u32,
    pub blocked_count: u32,
    pub default_bytes: u64,
    pub selectable_bytes: u64,
    pub total_bytes: u64,
    pub trash: TrashInfo,
}

pub struct SmartInput<'a> {
    pub home: &'a Path,
    pub temp_dir: &'a Path,
    pub installed_apps: &'a [AppInfo],
    pub running: &'a [RunningApp],
    pub running_known: bool,
    pub policy: &'a ProtectionPolicy,
    pub now_ms: i64,
    pub temp_min_age_days: u32,
    pub temp_dir_min_age_days: u32,
    pub log_min_age_days: u32,
    pub crash_min_age_days: u32,
    pub scope: &'a SmartScope,
}

fn path_display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn scan_identity_from_meta(meta: &fs::Metadata, regular: bool) -> ScanIdentity {
    #[cfg(unix)]
    let (dev, ino, blocks) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino(), meta.blocks())
    };
    #[cfg(not(unix))]
    let (dev, ino, blocks) = (0u64, 0u64, 0u64);
    ScanIdentity {
        dev,
        ino,
        size: if regular { meta.len() } else { 0 },
        blocks: if regular { blocks } else { 0 },
        mtime_ms: meta_mtime_ms(meta),
        regular,
    }
}

#[derive(Debug, Clone, Default)]
struct PathSize {
    identity: Option<ScanIdentity>,
    size_known: bool,
    accessible: bool,
    allocated_bytes: u64,
    logical_bytes: u64,
    files: u64,
    mtime_ms: Option<i64>,
    kind: String,
    error: Option<String>,
}

fn inspect_path(path: &Path, cancel: &dyn Fn() -> bool) -> PathSize {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return PathSize {
            error: Some("unreadable".to_string()),
            ..Default::default()
        };
    };
    if meta.file_type().is_symlink() {
        return PathSize {
            kind: "symlink".to_string(),
            size_known: true,
            accessible: false,
            mtime_ms: Some(meta_mtime_ms(&meta)),
            error: Some("symlink".to_string()),
            ..Default::default()
        };
    }
    let identity = scan_identity_from_meta(&meta, meta.is_file());
    if meta.is_dir() {
        let summary = summarize_dir_cancellable_fast(path, Some(cancel));
        if summary.error.is_some() {
            return PathSize {
                identity: Some(identity),
                kind: "dir".to_string(),
                size_known: false,
                accessible: false,
                files: summary.size.files,
                mtime_ms: summary.newest_mtime_ms.or(Some(meta_mtime_ms(&meta))),
                error: summary.error,
                ..Default::default()
            };
        }
        return PathSize {
            identity: Some(identity),
            kind: "dir".to_string(),
            size_known: true,
            accessible: true,
            allocated_bytes: summary.size.allocated_bytes,
            logical_bytes: summary.size.logical_bytes,
            files: summary.size.files + summary.size.symlinks,
            mtime_ms: summary.newest_mtime_ms.or(Some(meta_mtime_ms(&meta))),
            error: None,
        };
    }
    if meta.is_file() {
        let s = stat_file(path);
        return PathSize {
            identity: Some(identity),
            kind: "file".to_string(),
            size_known: s.is_some(),
            accessible: true,
            allocated_bytes: s.map(|x| x.allocated_bytes).unwrap_or(0),
            logical_bytes: s.map(|x| x.logical_bytes).unwrap_or(0),
            files: 1,
            mtime_ms: Some(meta_mtime_ms(&meta)),
            error: None,
        };
    }
    PathSize {
        identity: None,
        kind: "other".to_string(),
        accessible: false,
        error: Some("unsupported_kind".to_string()),
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn make_item(
    rule_id: &str,
    path: &Path,
    category: &str,
    tier: &str,
    risk: &str,
    evidence: &str,
    confidence: &str,
    default_selected: bool,
    batch_allowed: bool,
    reason: &str,
    impact: &str,
    guard: &str,
    app_bundle_id: Option<&str>,
    notes: Vec<String>,
    cancel: &dyn Fn() -> bool,
) -> SmartItem {
    let def = rule_def(rule_id);
    let ps = inspect_path(path, cancel);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_display(path));
    let blocked = !ps.accessible && ps.size_known && ps.error.as_deref() == Some("symlink");
    SmartItem {
        id: fnv1a_hex(&["smart", rule_id, &path_display(path)]),
        rule_id: rule_id.to_string(),
        rule_version: def.map(|d| d.version).unwrap_or(1),
        category: category.to_string(),
        name,
        path: path_display(path),
        kind: ps.kind.clone(),
        tier: tier.to_string(),
        risk: risk.to_string(),
        evidence: evidence.to_string(),
        confidence: confidence.to_string(),
        default_selected: default_selected && ps.accessible && !blocked,
        batch_allowed,
        selectable: ps.accessible && !blocked,
        recoverable: true,
        action: "quarantine".to_string(),
        size_known: ps.size_known,
        accessible: ps.accessible,
        allocated_bytes: ps.allocated_bytes,
        logical_bytes: ps.logical_bytes,
        files: ps.files,
        mtime_ms: ps.mtime_ms,
        scan_identity: ps.identity,
        reason: reason.to_string(),
        impact: impact.to_string(),
        guard: guard.to_string(),
        app_bundle_id: app_bundle_id.map(|s| s.to_string()),
        blocked,
        blocked_reason: if blocked {
            Some("symlink_or_special".to_string())
        } else {
            None
        },
        protected: false,
        notes,
    }
}

fn apply_policy_and_block(item: &mut SmartItem, policy: &ProtectionPolicy) {
    let path = Path::new(&item.path);
    if let Some(reason) = policy
        .is_protected(path)
        .or_else(|| policy.user_protection_reason(path))
    {
        item.protected = true;
        item.blocked = true;
        item.blocked_reason = Some("protected".to_string());
        item.selectable = false;
        item.default_selected = false;
        item.batch_allowed = false;
        item.notes.push(format!("受保护：{reason}"));
    } else if policy.is_excluded(path) {
        item.blocked = true;
        item.blocked_reason = Some("excluded".to_string());
        item.selectable = false;
        item.default_selected = false;
        item.batch_allowed = false;
    }
}

fn is_app_running(app: &AppInfo, running: &[RunningApp]) -> bool {
    running.iter().any(|r| {
        if let (Some(rb), Some(b)) = (r.bundle_id.as_deref(), app.bundle_id.as_deref()) {
            if rb.eq_ignore_ascii_case(b) {
                return true;
            }
        }
        r.path
            .as_deref()
            .map(|p| Path::new(p).starts_with(Path::new(&app.path)))
            .unwrap_or(false)
    })
}

// ---------------------------------------------------------------------------
// Collectors
// ---------------------------------------------------------------------------

fn collect_app_caches(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    warnings: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) {
    let caches_root = input.home.join("Library/Caches");
    let Ok(rd) = crate::access::read_dir_counted(&caches_root) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if !is_reverse_dns(&name) || name.to_ascii_lowercase().starts_with("com.apple.") {
            continue;
        }
        if name.eq_ignore_ascii_case("Homebrew") {
            continue; // handled by generic cache rule
        }
        let installed: Option<&AppInfo> = input.installed_apps.iter().find(|a| {
            a.bundle_id
                .as_deref()
                .map(|b| b.eq_ignore_ascii_case(&name))
                .unwrap_or(false)
        });
        let Some(app) = installed else {
            continue; // uninstalled app caches are handled by smart.leftovers.v1 via R3 model
        };
        if is_browser_bundle(app.bundle_id.as_deref()) {
            continue; // browser caches use conservative browser rules
        }
        let mut item = make_item(
            "smart.app_cache.v1",
            &path,
            "app_cache",
            "A",
            "low",
            "exact_bundle_id",
            "certain",
            false,
            true,
            "cleanup.smart.why.appCache",
            "cleanup.smart.impact.appCache",
            "app_not_running",
            app.bundle_id.as_deref(),
            vec![],
            cancel,
        );
        apply_policy_and_block(&mut item, input.policy);
        if item.selectable {
            if is_sensitive_bundle(app.bundle_id.as_deref()) {
                item.protected = true;
                item.blocked = true;
                item.blocked_reason = Some("protected_app".to_string());
                item.selectable = false;
            } else if app.is_self {
                item.protected = true;
                item.blocked = true;
                item.blocked_reason = Some("protected_app".to_string());
                item.selectable = false;
                item.notes.push("MuxLayer 自身数据受保护".to_string());
            } else if input.running_known && is_app_running(app, input.running) {
                item.blocked = true;
                item.blocked_reason = Some("app_running".to_string());
                item.selectable = false;
                item.notes
                    .push("应用正在运行，无法安全清理其缓存".to_string());
            } else if !input.running_known {
                item.default_selected = false;
                item.notes
                    .push("无法确认应用是否正在运行，默认不勾选".to_string());
            } else {
                item.default_selected = true;
            }
        }
        items.push(item);
    }
    let _ = warnings;
}

fn collect_generic_caches(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    cancel: &dyn Fn() -> bool,
) {
    let path = input.home.join("Library/Caches/Homebrew");
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    let mut item = make_item(
        "smart.cache_generic.v1",
        &path,
        "cache_generic",
        "C",
        "low",
        "rule_path",
        "certain",
        false,
        true,
        "cleanup.smart.why.genericCache",
        "cleanup.smart.impact.genericCache",
        "user_confirm",
        None,
        vec!["Homebrew 缓存，清理后需要时会在下次安装时重新下载".to_string()],
        cancel,
    );
    apply_policy_and_block(&mut item, input.policy);
    items.push(item);
}

fn collect_app_logs(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    warnings: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) {
    let logs_root = input.home.join("Library/Logs");
    let Ok(rd) = crate::access::read_dir_counted(&logs_root) else {
        return;
    };
    let cutoff = input.now_ms - i64::from(input.log_min_age_days) * DAY_MS;
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    let mut added = 0usize;
    for dir in entries {
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if name == "DiagnosticReports" {
            continue;
        }
        if !is_reverse_dns(&name) || name.to_ascii_lowercase().starts_with("com.apple.") {
            continue;
        }
        let Some(app) = input.installed_apps.iter().find(|a| {
            a.bundle_id
                .as_deref()
                .map(|b| b.eq_ignore_ascii_case(&name))
                .unwrap_or(false)
        }) else {
            continue;
        };
        let running = input.running_known && is_app_running(app, input.running);
        for entry in WalkDir::new(&dir)
            .max_depth(3)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if entry.depth() == 0 || added >= 800 {
                continue;
            }
            let ft = entry.file_type();
            if !ft.is_file() {
                continue;
            }
            let Ok(m) = entry.metadata() else {
                continue;
            };
            let mtime = meta_mtime_ms(&m);
            if mtime > cutoff {
                continue; // recently written / active log stays untouched
            }
            let path = entry.path();
            let mut item = make_item(
                "smart.app_logs.v1",
                path,
                "logs",
                "A",
                "low",
                "exact_bundle_id",
                "certain",
                false, // logs are never default-selected (R0.1 conservative rule)
                true,
                "cleanup.smart.why.appLogs",
                "cleanup.smart.impact.appLogs",
                "app_not_running",
                app.bundle_id.as_deref(),
                vec!["早于保留期的历史日志".to_string()],
                cancel,
            );
            apply_policy_and_block(&mut item, input.policy);
            if item.selectable {
                if running {
                    item.blocked = true;
                    item.blocked_reason = Some("app_running".to_string());
                    item.selectable = false;
                } else if is_sensitive_bundle(app.bundle_id.as_deref()) {
                    item.blocked = true;
                    item.blocked_reason = Some("protected_app".to_string());
                    item.selectable = false;
                } else if !input.running_known {
                    item.notes
                        .push("无法确认应用是否正在运行，默认不勾选".to_string());
                }
            }
            items.push(item);
            added += 1;
        }
    }
    let _ = warnings;
}

fn collect_crash_reports(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    cancel: &dyn Fn() -> bool,
) {
    let dir = input.home.join("Library/Logs/DiagnosticReports");
    let Ok(rd) = crate::access::read_dir_counted(&dir) else {
        return;
    };
    let cutoff = input.now_ms - i64::from(input.crash_min_age_days) * DAY_MS;
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "ips" | "crash" | "diag" | "spin" | "hang") {
            continue;
        }
        if meta_mtime_ms(&meta) > cutoff {
            continue;
        }
        let mut item = make_item(
            "smart.crash_reports.v1",
            &path,
            "crash_reports",
            "D",
            "medium",
            "rule_path",
            "certain",
            false,
            true,
            "cleanup.smart.why.crashReports",
            "cleanup.smart.impact.crashReports",
            "user_confirm",
            None,
            vec!["崩溃与诊断报告，若正在排查问题建议保留".to_string()],
            cancel,
        );
        apply_policy_and_block(&mut item, input.policy);
        items.push(item);
    }
}

fn shared_temp_guard(input: &SmartInput<'_>) -> bool {
    let t = input.temp_dir;
    t == Path::new("/tmp")
        || t == Path::new("/private/tmp")
        || t == input.home
        || t == Path::new("/")
        || t == Path::new("/private/var/tmp")
        || t == Path::new("/var/tmp")
}

fn collect_temp(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    warnings: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) {
    if shared_temp_guard(input) {
        warnings.push("跳过共享临时目录 /tmp 或无效的临时目录范围".to_string());
        return;
    }
    let Ok(rd) = crate::access::read_dir_counted(input.temp_dir) else {
        return;
    };
    let file_cutoff = input.now_ms - i64::from(input.temp_min_age_days) * DAY_MS;
    let dir_cutoff = input.now_ms - i64::from(input.temp_dir_min_age_days) * DAY_MS;
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue; // never follow or delete symlinks in temp
        }
        let mtime = meta_mtime_ms(&meta);
        if meta.is_file() {
            if mtime > file_cutoff {
                continue;
            }
            let mut item = make_item(
                "smart.user_temp.files.v1",
                &path,
                "temp",
                "D",
                "medium",
                "temp_root_file",
                "likely",
                false,
                false,
                "cleanup.smart.why.tempFiles",
                "cleanup.smart.impact.tempFiles",
                "user_confirm",
                None,
                vec!["属于当前用户的临时目录；是否仍被其他进程引用无法确认".to_string()],
                cancel,
            );
            apply_policy_and_block(&mut item, input.policy);
            if !item.blocked && item.selectable {
                item.batch_allowed = false;
            }
            items.push(item);
        } else if meta.is_dir() {
            if mtime > dir_cutoff {
                continue;
            }
            let ps = inspect_path(&path, cancel);
            if !ps.accessible {
                continue;
            }
            if ps.mtime_ms.map(|m| m > dir_cutoff).unwrap_or(true) {
                continue; // content modified recently -> not expired
            }
            if ps.files == 0 {
                continue;
            }
            let mut item = make_item(
                "smart.user_temp.dirs.v1",
                &path,
                "temp",
                "D",
                "medium",
                "temp_root_dir",
                "likely",
                false,
                false,
                "cleanup.smart.why.tempDirs",
                "cleanup.smart.impact.tempDirs",
                "user_confirm",
                None,
                vec!["超过过期阈值的临时目录；默认不选，逐项确认".to_string()],
                cancel,
            );
            apply_policy_and_block(&mut item, input.policy);
            items.push(item);
        }
    }
}

struct BrowserVendor {
    name: &'static str,
    rule_id: &'static str,
    running_bundle_ids: &'static [&'static str],
    /// Base directory relative to `~/Library`.
    base_rel: &'static str,
    /// Subdirectory under the base that contains per-profile directories.
    profiles_rel: &'static str,
    /// Cache directory names directly under each profile directory.
    cache_dirs: &'static [&'static str],
}

const CHROMIUM_CACHE_DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "ShaderCache",
    "GrShaderCache",
    "DawnWebGPUCache",
    "DawnGraphiteCache",
];

const VENDORS: &[BrowserVendor] = &[
    BrowserVendor {
        name: "Google Chrome",
        rule_id: "smart.browser_cache.chrome.v1",
        running_bundle_ids: &["com.google.chrome"],
        base_rel: "Application Support",
        profiles_rel: "Google/Chrome",
        cache_dirs: CHROMIUM_CACHE_DIRS,
    },
    BrowserVendor {
        name: "Chromium",
        rule_id: "smart.browser_cache.chromium.v1",
        running_bundle_ids: &["org.chromium.chromium"],
        base_rel: "Application Support",
        profiles_rel: "Chromium",
        cache_dirs: CHROMIUM_CACHE_DIRS,
    },
    BrowserVendor {
        name: "Microsoft Edge",
        rule_id: "smart.browser_cache.edge.v1",
        running_bundle_ids: &["com.microsoft.edgemac"],
        base_rel: "Application Support",
        profiles_rel: "Microsoft Edge",
        cache_dirs: CHROMIUM_CACHE_DIRS,
    },
    BrowserVendor {
        name: "Brave",
        rule_id: "smart.browser_cache.brave.v1",
        running_bundle_ids: &["com.brave.browser"],
        base_rel: "Application Support",
        profiles_rel: "BraveSoftware/Brave-Browser",
        cache_dirs: CHROMIUM_CACHE_DIRS,
    },
    BrowserVendor {
        name: "Firefox",
        rule_id: "smart.browser_cache.firefox.v1",
        running_bundle_ids: &["org.mozilla.firefox"],
        base_rel: "Caches",
        profiles_rel: "Firefox/Profiles",
        cache_dirs: &["cache2", "startupCache"],
    },
];

fn collect_browser_caches(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    warnings: &mut Vec<String>,
    cancel: &dyn Fn() -> bool,
) {
    for vendor in VENDORS {
        let brand_running = input.running.iter().any(|r| {
            r.bundle_id
                .as_deref()
                .map(|b| {
                    vendor
                        .running_bundle_ids
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(b))
                })
                .unwrap_or(false)
        });
        if brand_running {
            warnings.push(format!("{} 正在运行，缓存已阻止清理", vendor.name));
        }
        let base = input
            .home
            .join("Library")
            .join(vendor.base_rel)
            .join(vendor.profiles_rel);
        let Ok(rd) = crate::access::read_dir_counted(&base) else {
            continue;
        };
        let mut profiles: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        profiles.sort();
        for profile in profiles {
            let Ok(pm) = fs::symlink_metadata(&profile) else {
                continue;
            };
            if pm.file_type().is_symlink() || !pm.is_dir() {
                continue;
            }
            for cache_dir in vendor.cache_dirs {
                let path = profile.join(cache_dir);
                let Ok(cm) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if cm.file_type().is_symlink() || !cm.is_dir() {
                    continue;
                }
                let mut item = make_item(
                    vendor.rule_id,
                    &path,
                    "browser_cache",
                    "A",
                    "low",
                    "browser_profile_cache",
                    "certain",
                    false,
                    true,
                    "cleanup.smart.why.browserCache",
                    "cleanup.smart.impact.browserCache",
                    "browser_not_running",
                    vendor.running_bundle_ids.first().copied(),
                    vec![format!(
                        "{} · 仅磁盘/代码缓存，浏览器配置与用户数据不在此范围",
                        vendor.name
                    )],
                    cancel,
                );
                apply_policy_and_block(&mut item, input.policy);
                if item.selectable {
                    if brand_running {
                        item.blocked = true;
                        item.blocked_reason = Some("browser_running".to_string());
                        item.selectable = false;
                        item.notes
                            .push("浏览器正在运行，请先完全退出浏览器".to_string());
                    } else if !input.running_known {
                        item.default_selected = false;
                        item.notes
                            .push("无法确认浏览器是否正在运行，默认不勾选".to_string());
                    } else {
                        item.default_selected = true;
                    }
                }
                items.push(item);
            }
        }
    }
}

fn collect_installers(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    cancel: &dyn Fn() -> bool,
) {
    let downloads = input.home.join("Downloads");
    let Ok(rd) = crate::access::read_dir_counted(&downloads) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "dmg" | "pkg" | "mpkg") {
            continue;
        }
        let mut item = make_item(
            "smart.installers.v1",
            &path,
            "installers",
            "C",
            "medium",
            "installer_extension",
            "certain",
            false,
            false,
            "cleanup.smart.why.installers",
            "cleanup.smart.impact.installers",
            "user_confirm",
            None,
            vec![
                "安装包属于用户资产：默认不选，需逐项确认；ZIP 等其他归档不识别为安装包"
                    .to_string(),
            ],
            cancel,
        );
        apply_policy_and_block(&mut item, input.policy);
        items.push(item);
    }
}

fn collect_leftovers(
    input: &SmartInput<'_>,
    items: &mut Vec<SmartItem>,
    cancel: &dyn Fn() -> bool,
) {
    let installed: HashSet<String> = input
        .installed_apps
        .iter()
        .filter_map(|a| a.bundle_id.as_ref().map(|b| b.to_ascii_lowercase()))
        .collect();
    let scan = scan_leftovers(&LeftoverInput {
        home: input.home,
        installed_bundle_ids: &installed,
        policy: input.policy,
    });
    for l in scan.items {
        if l.system_level {
            continue;
        }
        let ps = inspect_path(Path::new(&l.path), cancel);
        let leftover_reason = l.reason.clone();
        items.push(SmartItem {
            id: fnv1a_hex(&["smart", "smart.leftovers.v1", &l.path]),
            rule_id: "smart.leftovers.v1".to_string(),
            rule_version: 1,
            category: "leftovers".to_string(),
            name: l.label,
            path: l.path,
            kind: l.kind,
            tier: "D".to_string(),
            risk: l.risk,
            evidence: l.evidence,
            confidence: l.confidence,
            default_selected: false,
            batch_allowed: false,
            selectable: l.selectable && ps.accessible,
            recoverable: true,
            action: "quarantine".to_string(),
            size_known: l.size_known,
            accessible: l.accessible,
            allocated_bytes: l.allocated_bytes,
            logical_bytes: l.logical_bytes,
            files: l.files,
            mtime_ms: l.mtime_ms,
            scan_identity: ps.identity,
            reason: l.reason,
            impact: "cleanup.smart.impact.leftovers".to_string(),
            guard: "user_confirm".to_string(),
            app_bundle_id: None,
            blocked: l.system_level || l.protected || !l.accessible,
            blocked_reason: l.protected_reason.or(if !l.accessible {
                Some(leftover_reason)
            } else {
                None
            }),
            protected: l.protected,
            notes: l.notes,
        });
    }
}

// ---------------------------------------------------------------------------
// Scan entry point
// ---------------------------------------------------------------------------

pub fn scan_smart(input: &SmartInput<'_>) -> SmartScan {
    scan_smart_cancellable(input, &|| false)
}

/// Cancellable variant used by long-running desktop scans. When `cancel`
/// returns true the in-flight directory measurement stops early; the caller
/// must discard the partial result.
pub fn scan_smart_cancellable(input: &SmartInput<'_>, cancel: &dyn Fn() -> bool) -> SmartScan {
    let mut items: Vec<SmartItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    if input.scope.app_cache && !cancel() {
        collect_app_caches(input, &mut items, &mut warnings, cancel);
    }
    if input.scope.cache_generic && !cancel() {
        collect_generic_caches(input, &mut items, cancel);
    }
    if input.scope.logs && !cancel() {
        collect_app_logs(input, &mut items, &mut warnings, cancel);
    }
    if input.scope.crash_reports && !cancel() {
        collect_crash_reports(input, &mut items, cancel);
    }
    if input.scope.temp && !cancel() {
        collect_temp(input, &mut items, &mut warnings, cancel);
    }
    if input.scope.browser_cache && !cancel() {
        collect_browser_caches(input, &mut items, &mut warnings, cancel);
    }
    if input.scope.installers && !cancel() {
        collect_installers(input, &mut items, cancel);
    }
    if input.scope.leftovers && !cancel() {
        collect_leftovers(input, &mut items, cancel);
    }
    if cancel() {
        warnings.push("已取消".to_string());
    }

    // Final safety pass: default-selected only for tier A + auto rule +
    // accessible + not blocked + not protected + not running-guarded.
    for item in &mut items {
        let def = rule_def(&item.rule_id);
        let auto = def.map(|d| d.default_mode == "auto").unwrap_or(false);
        if !auto || item.tier != "A" || item.blocked || !item.selectable || item.protected {
            item.default_selected = false;
        }
        if matches!(item.guard.as_str(), "user_confirm") && item.confidence == "heuristic" {
            item.default_selected = false;
        }
        if !item.selectable {
            item.default_selected = false;
        }
    }
    items.sort_by(|a, b| {
        b.default_selected
            .cmp(&a.default_selected)
            .then_with(|| a.blocked.cmp(&b.blocked))
            .then_with(|| b.allocated_bytes.cmp(&a.allocated_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut categories: Vec<CategorySummary> = Vec::new();
    for def in smart_rule_defs() {
        let cat = def.category;
        if categories.iter().any(|c| c.category == cat) {
            continue;
        }
        let cat_items: Vec<&SmartItem> = items.iter().filter(|i| i.category == cat).collect();
        let mut rule_ids: Vec<String> = Vec::new();
        for it in &cat_items {
            if !rule_ids.contains(&it.rule_id) {
                rule_ids.push(it.rule_id.clone());
            }
        }
        categories.push(CategorySummary {
            category: cat.to_string(),
            item_count: cat_items.len() as u32,
            selectable_count: cat_items.iter().filter(|i| i.selectable).count() as u32,
            default_count: cat_items.iter().filter(|i| i.default_selected).count() as u32,
            default_bytes: cat_items
                .iter()
                .filter(|i| i.default_selected)
                .map(|i| i.allocated_bytes)
                .sum(),
            selectable_bytes: cat_items
                .iter()
                .filter(|i| i.selectable)
                .map(|i| i.allocated_bytes)
                .sum(),
            total_bytes: cat_items.iter().map(|i| i.allocated_bytes).sum(),
            rule_ids,
        });
    }

    let default_bytes: u64 = items
        .iter()
        .filter(|i| i.default_selected)
        .map(|i| i.allocated_bytes)
        .sum();
    let selectable_bytes: u64 = items
        .iter()
        .filter(|i| i.selectable)
        .map(|i| i.allocated_bytes)
        .sum();
    let total_bytes: u64 = items.iter().map(|i| i.allocated_bytes).sum();
    let protected_count = items.iter().filter(|i| i.protected).count() as u32;
    let inaccessible_count = items.iter().filter(|i| !i.accessible).count() as u32;
    let blocked_count = items.iter().filter(|i| i.blocked).count() as u32;
    let trash = trash_info(input.home);
    let scanned_at_ms = now_ms();
    SmartScan {
        scan_id: fnv1a_hex(&["smartscan", &scanned_at_ms.to_string()]),
        scanned_at_ms,
        rules_version: SMART_RULES_VERSION.to_string(),
        items,
        categories,
        warnings,
        running_known: input.running_known,
        protected_count,
        inaccessible_count,
        blocked_count,
        default_bytes,
        selectable_bytes,
        total_bytes,
        trash,
    }
}

// ---------------------------------------------------------------------------
// Trash (display + explicit irreversible purge)
// ---------------------------------------------------------------------------

pub fn trash_info(home: &Path) -> TrashInfo {
    let path = home.join(".Trash");
    let path_str = path_display(&path);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return TrashInfo {
            path: path_str,
            exists: false,
            size_known: true,
            accessible: true,
            allocated_bytes: 0,
            logical_bytes: 0,
            files: 0,
            warning: None,
        };
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return TrashInfo {
            path: path_str,
            exists: true,
            size_known: false,
            accessible: false,
            allocated_bytes: 0,
            logical_bytes: 0,
            files: 0,
            warning: Some("废纸篓不是可访问的目录".to_string()),
        };
    }
    let summary = summarize_dir_fast(&path);
    TrashInfo {
        path: path_str,
        exists: true,
        size_known: summary.error.is_none(),
        accessible: summary.error.is_none(),
        allocated_bytes: summary.size.allocated_bytes,
        logical_bytes: summary.size.logical_bytes,
        files: summary.size.files + summary.size.symlinks,
        warning: summary.error,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntryOutcome {
    pub path: String,
    pub status: String,
    pub freed_bytes: u64,
    pub reason: Option<String>,
    pub skipped_symlink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashPurgeResult {
    pub status: String,
    pub entries: Vec<TrashEntryOutcome>,
    pub freed_bytes: u64,
    pub skipped: u32,
    pub failed: u32,
    pub cancelled: bool,
}

/// Permanently empty the user's `~/.Trash` under the given (lab or real)
/// home directory. Only called from an explicit, double-confirmed user
/// action. Symlinks and special files are skipped; every entry is
/// identity-checked immediately before deletion.
pub fn purge_trash(home: &Path, cancel: &dyn Fn() -> bool) -> TrashPurgeResult {
    let trash = home.join(".Trash");
    let mut entries: Vec<TrashEntryOutcome> = Vec::new();
    let mut freed = 0u64;
    let mut skipped = 0u32;
    let mut failed = 0u32;
    let mut cancelled = false;
    let Ok(rd) = crate::access::read_dir_counted(&trash) else {
        return TrashPurgeResult {
            status: "failed".to_string(),
            entries,
            freed_bytes: 0,
            skipped: 0,
            failed: 1,
            cancelled: false,
        };
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if cancel() {
            cancelled = true;
            break;
        }
        let path_str = path_display(&path);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            failed += 1;
            entries.push(TrashEntryOutcome {
                path: path_str,
                status: "failed".to_string(),
                freed_bytes: 0,
                reason: Some("无法读取目标".to_string()),
                skipped_symlink: false,
            });
            continue;
        };
        if meta.file_type().is_symlink() || !(meta.is_file() || meta.is_dir()) {
            skipped += 1;
            entries.push(TrashEntryOutcome {
                path: path_str,
                status: "skipped".to_string(),
                freed_bytes: 0,
                reason: Some("符号链接或特殊文件已跳过".to_string()),
                skipped_symlink: true,
            });
            continue;
        }
        let captured: Result<(PlanTarget, _), _> = capture_target(&path);
        let Ok((target, _meta)) = captured else {
            failed += 1;
            entries.push(TrashEntryOutcome {
                path: path_str,
                status: "failed".to_string(),
                freed_bytes: 0,
                reason: Some("无法建立目标快照".to_string()),
                skipped_symlink: false,
            });
            continue;
        };
        let outcome = if target.kind == "dir" {
            delete_confirmed_tree(&path, &target, cancel)
        } else {
            delete_confirmed_file(&path, &target, cancel)
        };
        match outcome {
            Ok(res) => {
                let status = match res.status {
                    OutcomeStatus::Completed => "completed",
                    OutcomeStatus::Cancelled => "cancelled",
                    OutcomeStatus::PartiallyCompleted => "partially_completed",
                    _ => "failed",
                };
                if status == "completed" {
                    freed += res.freed_bytes;
                } else if status == "cancelled" {
                    freed += res.freed_bytes;
                    cancelled = true;
                } else {
                    failed += 1;
                }
                entries.push(TrashEntryOutcome {
                    path: path_str,
                    status: status.to_string(),
                    freed_bytes: res.freed_bytes,
                    reason: res.reason,
                    skipped_symlink: false,
                });
            }
            Err(e) => {
                failed += 1;
                entries.push(TrashEntryOutcome {
                    path: path_str,
                    status: "skipped".to_string(),
                    freed_bytes: 0,
                    reason: Some(e.message),
                    skipped_symlink: false,
                });
            }
        }
    }
    let status = if cancelled {
        "cancelled"
    } else if failed > 0 && freed == 0 {
        "failed"
    } else if failed > 0 || skipped > 0 {
        "partially_completed"
    } else {
        "completed"
    };
    TrashPurgeResult {
        status: status.to_string(),
        entries,
        freed_bytes: freed,
        skipped,
        failed,
        cancelled,
    }
}

/// Shared helper used by tests: match a running app list entry against a
/// bundle id (exposed for consistency checks).
pub fn running_has_bundle(running: &[RunningApp], bundle_id: &str) -> bool {
    running.iter().any(|r| {
        r.bundle_id
            .as_deref()
            .map(|b| b.eq_ignore_ascii_case(bundle_id))
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_ids_are_unique_and_complete() {
        let defs = smart_rule_defs();
        let mut ids: HashSet<&str> = HashSet::new();
        for d in defs {
            assert!(ids.insert(d.id), "duplicate rule id {}", d.id);
            assert!(d.id.starts_with("smart."), "rule id prefix {}", d.id);
            assert!(!d.name_key.is_empty());
            assert_eq!(d.action, "quarantine");
            assert!(d.recoverable);
            assert!(d.platform == "macos");
            if d.default_mode == "auto" {
                assert_eq!(d.tier, "A", "only tier A rules may auto-select");
            }
        }
        // Each vendor browser family has its own rule.
        for id in [
            "smart.browser_cache.chrome.v1",
            "smart.browser_cache.chromium.v1",
            "smart.browser_cache.edge.v1",
            "smart.browser_cache.brave.v1",
            "smart.browser_cache.firefox.v1",
        ] {
            assert!(rule_def(id).is_some());
        }
    }
}
