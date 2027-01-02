//! R6 — read-only startup item / background component discovery.
//!
//! Strictly read-only: discovers LaunchAgents (user and all-users),
//! LaunchDaemons, system launchd plists (optional), app-embedded helper
//! components and (when a non-privileged record source is explicitly supplied
//! by a caller) Background Task Management login item records. Running/loaded
//! state is only reported when authoritative (`launchctl list` /
//! `launchctl print`); a plist existing on disk is never treated as "running"
//! or "enabled". Never edits, deletes, bootstraps or bootouts any service; the
//! capability matrix records what macOS officially allows and who has the
//! authority.
//!
//! IMPORTANT: macOS's `sfltool dumpbtm` triggers an administrator authorization
//! prompt. This product NEVER invokes `sfltool` (nor any other privileged
//! helper); login items are surfaced as "requires System Settings" guidance
//! with a deep link to System Settings › General › Login Items & Extensions.
//! The optional `BtmRecord` input exists only for records supplied by a caller
//! that already holds authorization; the adapter always passes an empty list
//! and `btm_readable = false`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::app::{bundle_from_program_path, AppInfo};
use crate::plist_min::read_plist;
use crate::util::{fnv1a_hex, is_reverse_dns, now_ms};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupItem {
    pub id: String,
    pub name: String,
    pub label: Option<String>,
    /// user_launch_agent | global_launch_agent | system_launch_agent |
    /// system_launch_daemon | app_launch_agent | app_launch_daemon |
    /// app_component | login_item | privileged_helper
    pub kind: String,
    /// user | all_users | system | app | login_items
    pub domain: String,
    pub path: String,
    pub program: Option<String>,
    pub associated_app: Option<String>,
    pub bundle_id: Option<String>,
    pub app_installed: Option<bool>,
    pub is_system: bool,
    pub signer: Option<String>,
    pub team_id: Option<String>,
    pub signed: Option<bool>,
    /// running | loaded_not_running | not_loaded | orphan | target_missing |
    /// invalid | enabled | disabled | unknown
    pub state: String,
    pub status_known: bool,
    pub running_pid: Option<i64>,
    pub attention: bool,
    pub attention_reasons: Vec<String>,
    pub run_at_load: Option<bool>,
    pub keep_alive: Option<bool>,
    /// enabled | disabled | disallowed | ... from BTM when available
    pub btm_status: Option<String>,
    pub launch_type: String,
    /// supported | read_only | requires_system_settings |
    /// requires_additional_privilege | unsupported | unknown
    pub capability: String,
    /// open_login_items_settings | open_app | reveal_file | none
    pub action_hint: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupCounts {
    pub total: u32,
    pub running: u32,
    pub loaded_not_running: u32,
    pub not_loaded: u32,
    pub orphan: u32,
    pub target_missing: u32,
    pub invalid: u32,
    pub unknown: u32,
    pub enabled_login_items: u32,
    pub disabled_login_items: u32,
    pub attention: u32,
    pub user_agents: u32,
    pub global_agents: u32,
    pub daemons: u32,
    pub app_components: u32,
    pub login_items: u32,
    pub system_items: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityRow {
    pub capability: String,
    pub description_key: String,
    pub applies_to: Vec<String>,
    /// supported | read_only | requires_system_settings |
    /// requires_additional_privilege | unsupported | unknown
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupScan {
    pub scan_id: String,
    pub scanned_at_ms: i64,
    pub duration_ms: i64,
    pub items: Vec<StartupItem>,
    pub counts: StartupCounts,
    pub warnings: Vec<String>,
    pub btm_readable: bool,
    pub btm_record_count: usize,
    pub gui_status_known: bool,
    pub capabilities: Vec<CapabilityRow>,
    pub os_version: Option<String>,
}

/// Parsed Background Task Management record (caller-supplied only; never
/// obtained by invoking `sfltool` from this product).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtmRecord {
    pub name: Option<String>,
    pub developer_name: Option<String>,
    pub team_id: Option<String>,
    /// Normalized lower-case type token, e.g. "login item", "legacy agent",
    /// "legacy daemon", "app", "developer", "background tasks".
    pub item_type: String,
    pub flags: Vec<String>,
    pub disposition: Vec<String>,
    pub identifier: Option<String>,
    pub url: Option<String>,
    pub executable_path: Option<String>,
    pub bundle_id: Option<String>,
    pub parent_identifier: Option<String>,
    pub embedded_identifiers: Vec<String>,
    pub assoc_bundle_ids: Vec<String>,
}

/// Parse a caller-supplied Background Task Management dump into structured
/// records (no process is spawned here). Tolerant of unknown
/// fields and localized prefixes; only English keys are recognized.
pub fn parse_btm_dump(text: &str) -> Vec<BtmRecord> {
    let mut records: Vec<BtmRecord> = Vec::new();
    let mut cur: Option<BtmRecord> = None;
    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.starts_with("#") && trimmed.ends_with(':') {
            if let Some(r) = cur.take() {
                records.push(r);
            }
            cur = Some(BtmRecord::default());
            continue;
        }
        // Continuation lines for embedded item identifiers.
        if let Some(rest) = trimmed.strip_prefix("#") {
            if let Some((_, id)) = rest.split_once(": ") {
                if let Some(r) = cur.as_mut() {
                    r.embedded_identifiers.push(id.trim().to_string());
                }
            }
            continue;
        }
        let Some(r) = cur.as_mut() else {
            continue;
        };
        let Some((key, value)) = split_key_value(trimmed) else {
            continue;
        };
        match key.as_str() {
            "Name" => r.name = clean_opt(value),
            "Developer Name" => r.developer_name = clean_opt(value),
            "Team Identifier" => r.team_id = clean_opt(value),
            "Type" => {
                // e.g. "legacy daemon (0x10010)"
                let t = value
                    .split('(')
                    .next()
                    .unwrap_or(value)
                    .trim()
                    .to_ascii_lowercase();
                r.item_type = t;
            }
            "Flags" => {
                let inner = value
                    .trim_start_matches('[')
                    .split(']')
                    .next()
                    .unwrap_or("");
                r.flags = inner
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "Disposition" => {
                let inner = value
                    .trim_start_matches('[')
                    .split(']')
                    .next()
                    .unwrap_or("");
                r.disposition = inner
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "Identifier" => r.identifier = clean_opt(value),
            "URL" => r.url = clean_opt(value),
            "Executable Path" => r.executable_path = clean_opt(value),
            "Bundle Identifier" => r.bundle_id = clean_opt(value),
            "Parent Identifier" => r.parent_identifier = clean_opt(value),
            "Assoc. Bundle IDs" => {
                let inner = value.trim_start_matches('[').trim_end_matches(']');
                r.assoc_bundle_ids = inner
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            _ => {}
        }
    }
    if let Some(r) = cur {
        records.push(r);
    }
    records
        .into_iter()
        .filter(|r| !r.item_type.is_empty())
        .collect()
}

fn split_key_value(trimmed: &str) -> Option<(String, &str)> {
    // Keys are right-aligned with spaces before the colon: "  Name: value".
    let idx = trimmed.find(": ")?;
    let key = trimmed[..idx].trim();
    if key.is_empty() || key.len() > 40 {
        return None;
    }
    Some((key.to_string(), trimmed[idx + 2..].trim()))
}

fn clean_opt(v: &str) -> Option<String> {
    let t = v.trim();
    if t.is_empty() || t == "(null)" {
        None
    } else {
        Some(t.to_string())
    }
}

/// Parse `launchctl list` output: `PID\tStatus\tLabel`. PID `-` means the
/// service is loaded but not currently running (`None`).
pub fn parse_launchctl_list(text: &str) -> HashMap<String, Option<i64>> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let pid_str = parts[0].trim();
        if pid_str == "PID" {
            continue;
        }
        let label = parts[2].trim();
        if label.is_empty() {
            continue;
        }
        let pid = pid_str.parse::<i64>().ok();
        out.insert(label.to_string(), pid);
    }
    out
}

/// Parse `launchctl print system/<label>` output for state/program details.
pub fn parse_launchctl_print(text: &str) -> Option<(String, Option<i64>)> {
    let mut state: Option<String> = None;
    let mut pid: Option<i64> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("state = ") {
            state = Some(v.trim().to_string());
        }
        if let Some(v) = t.strip_prefix("pid = ") {
            pid = v.trim().parse::<i64>().ok();
        }
    }
    let state = state?;
    let pid = match state.as_str() {
        "running" => pid,
        _ => None,
    };
    Some((state, pid))
}

#[derive(Debug, Clone)]
struct PlistInfo {
    label: Option<String>,
    program: Option<String>,
    run_at_load: Option<bool>,
    keep_alive: Option<bool>,
}

fn read_launchd_plist(path: &Path) -> Option<PlistInfo> {
    let value = read_plist(path).ok()?;
    let label = value
        .get_str("Label")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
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
    let keep_alive = value
        .get("KeepAlive")
        .and_then(|v| v.as_bool())
        .or_else(|| {
            // KeepAlive can also be a dict; any dict form means "keep alive".
            value
                .get("KeepAlive")
                .and_then(|v| v.as_dict())
                .map(|_| true)
        });
    Some(PlistInfo {
        label,
        program,
        run_at_load,
        keep_alive,
    })
}

fn app_meta_for_bundle(bundle: &Path) -> (Option<String>, Option<String>) {
    // (bundle_id, display name)
    let plist = bundle.join("Contents/Info.plist");
    if let Ok(v) = read_plist(&plist) {
        let bid = v
            .get_str("CFBundleIdentifier")
            .map(|s| s.trim().to_string())
            .filter(|s| is_reverse_dns(s));
        let name = v
            .get_str("CFBundleDisplayName")
            .or_else(|| v.get_str("CFBundleName"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        return (bid, name);
    }
    (None, None)
}

pub struct StartupInput<'a> {
    pub home: &'a Path,
    /// `launchctl list` GUI-domain map: label -> Some(pid) running / None loaded-not-running.
    pub gui_labels: &'a HashMap<String, Option<i64>>,
    pub gui_status_known: bool,
    /// Probed `launchctl print system/<label>` map for third-party daemons.
    pub system_labels: &'a HashMap<String, Option<i64>>,
    pub btm_records: &'a [BtmRecord],
    pub btm_readable: bool,
    pub installed_apps: &'a [AppInfo],
    pub include_system_builtins: bool,
    /// Overrides for unit tests (`/Library`, `/System/Library`, helper dir).
    pub global_library_dir: Option<&'a Path>,
    pub system_library_dir: Option<&'a Path>,
    pub privileged_helper_dir: Option<&'a Path>,
    pub probe_tools: bool,
    pub uid: u32,
}

fn probe_codesign(home: &Path, path: &Path) -> (Option<bool>, Option<String>, Option<String>) {
    let args: Vec<std::ffi::OsString> = vec![
        "-dv".into(),
        "--verbose=4".into(),
        path.as_os_str().to_os_string(),
    ];
    let env = vec![
        (
            std::ffi::OsString::from("PATH"),
            std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"),
        ),
        (
            std::ffi::OsString::from("HOME"),
            home.as_os_str().to_os_string(),
        ),
        (
            std::ffi::OsString::from("LC_ALL"),
            std::ffi::OsString::from("C"),
        ),
    ];
    let out = crate::proc::with_reason("codesign_startup", || {
        crate::proc::run_command(
            std::ffi::OsStr::new("/usr/bin/codesign"),
            &args,
            None,
            &env,
            std::time::Duration::from_millis(3000),
            128 * 1024,
        )
    });
    if out.spawn_error.is_some() {
        return (None, None, None);
    }
    let combined = format!("{}\n{}", out.stdout_lossy(), out.stderr_lossy());
    let info = crate::app::parse_codesign_dv(&combined);
    let signed = match info.signed {
        Some(v) => Some(v),
        None if out.ok() => Some(true),
        None => None,
    };
    (signed, info.team_id, info.signer)
}

/// Discover startup/background items. Read-only: no files or services are
/// modified.
pub fn scan_startup(input: &StartupInput<'_>) -> StartupScan {
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut items: Vec<StartupItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let global_lib = input
        .global_library_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/Library"));
    let system_lib = input
        .system_library_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/System/Library"));
    let helper_dir = input
        .privileged_helper_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| global_lib.join("PrivilegedHelperTools"));

    // BTM enrichment map: plist/bundle URL -> disposition string.
    let mut btm_by_url: BTreeMap<String, String> = BTreeMap::new();
    for rec in input.btm_records {
        if let Some(url) = rec.url.as_deref() {
            let disp = if rec.disposition.is_empty() {
                String::new()
            } else {
                rec.disposition.join(", ")
            };
            btm_by_url.insert(url.to_string(), disp);
        }
    }

    type SigCache = HashMap<String, (Option<bool>, Option<String>, Option<String>)>;
    let sig_cache: std::cell::RefCell<SigCache> = std::cell::RefCell::new(HashMap::new());
    let probe_program = |home: &Path,
                         target: &Path,
                         is_apple_system: bool|
     -> (Option<bool>, Option<String>, Option<String>, Option<String>) {
        if is_apple_system {
            return (Some(true), Some("Apple".to_string()), None, None);
        }
        if !input.probe_tools {
            return (None, None, None, None);
        }
        let key = target.to_string_lossy().into_owned();
        if let Some(cached) = sig_cache.borrow().get(&key).cloned() {
            return (cached.0, cached.2, cached.1, None);
        }
        let (signed, team, signer) = probe_codesign(home, target);
        sig_cache
            .borrow_mut()
            .insert(key, (signed, team.clone(), signer.clone()));
        (signed, signer, team, None)
    };

    // Collect plist directories with their domain metadata.
    struct PlistDir {
        dir: PathBuf,
        kind: &'static str,
        domain: &'static str,
        launch_type: &'static str,
        system_required: bool,
        builtin: bool,
    }
    let mut dirs: Vec<PlistDir> = vec![
        PlistDir {
            dir: input.home.join("Library/LaunchAgents"),
            kind: "user_launch_agent",
            domain: "user",
            launch_type: "launch_agent",
            system_required: false,
            builtin: false,
        },
        PlistDir {
            dir: global_lib.join("LaunchAgents"),
            kind: "global_launch_agent",
            domain: "all_users",
            launch_type: "launch_agent",
            system_required: true,
            builtin: false,
        },
        PlistDir {
            dir: global_lib.join("LaunchDaemons"),
            kind: "system_launch_daemon",
            domain: "system",
            launch_type: "launch_daemon",
            system_required: true,
            builtin: false,
        },
    ];
    if input.include_system_builtins {
        dirs.push(PlistDir {
            dir: system_lib.join("LaunchAgents"),
            kind: "system_launch_agent",
            domain: "system",
            launch_type: "launch_agent",
            system_required: false,
            builtin: true,
        });
        dirs.push(PlistDir {
            dir: system_lib.join("LaunchDaemons"),
            kind: "system_launch_daemon",
            domain: "system",
            launch_type: "launch_daemon",
            system_required: true,
            builtin: true,
        });
    }

    for pd in &dirs {
        let Ok(rd) = fs::read_dir(&pd.dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            if path.extension().map(|e| e != "plist").unwrap_or(true) {
                continue;
            }
            let path_str = path.to_string_lossy().into_owned();
            if !seen_paths.insert(path_str.clone()) {
                continue;
            }
            let file_stem = path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path_str.clone());
            let parsed = read_launchd_plist(&path);
            let label = parsed.as_ref().and_then(|p| p.label.clone());
            let program = parsed.as_ref().and_then(|p| p.program.clone());
            let is_apple = pd.builtin
                || label
                    .as_deref()
                    .map(|l| l.to_ascii_lowercase().starts_with("com.apple."))
                    .unwrap_or(false)
                || path_str.starts_with("/System/");
            let name = label.clone().unwrap_or_else(|| file_stem.clone());

            // Associated app via Program path inside a bundle.
            let mut associated_app: Option<String> = None;
            let mut bundle_id: Option<String> = None;
            let mut app_installed: Option<bool> = None;
            let mut attention_reasons: Vec<String> = Vec::new();
            let mut state = "unknown".to_string();
            let mut status_known = false;
            let mut running_pid: Option<i64> = None;

            if parsed.is_none() {
                state = "invalid".to_string();
                status_known = true;
                attention_reasons.push("plist_invalid".to_string());
            } else if let Some(prog) = program.as_deref() {
                if !Path::new(prog).is_absolute() {
                    state = "invalid".to_string();
                    status_known = true;
                    attention_reasons.push("program_not_absolute".to_string());
                } else if let Some(bundle) = bundle_from_program_path(prog) {
                    let installed = bundle.is_dir();
                    app_installed = Some(installed);
                    associated_app = Some(bundle.to_string_lossy().into_owned());
                    let (bid, _an) = app_meta_for_bundle(&bundle);
                    bundle_id = bid;
                    if !installed {
                        state = "orphan".to_string();
                        status_known = true;
                        attention_reasons.push("host_app_missing".to_string());
                    } else if !Path::new(prog).exists() {
                        state = "target_missing".to_string();
                        status_known = true;
                        attention_reasons.push("program_missing".to_string());
                    }
                } else if !Path::new(prog).exists() {
                    state = "target_missing".to_string();
                    status_known = true;
                    attention_reasons.push("program_missing".to_string());
                }
            } else if parsed.is_some() {
                attention_reasons.push("no_program".to_string());
            }

            // Running state only from authoritative launchctl maps.
            if !matches!(state.as_str(), "invalid" | "orphan" | "target_missing") {
                if pd.launch_type == "launch_agent" {
                    if input.gui_status_known {
                        if let Some(l) = label.as_deref() {
                            match input.gui_labels.get(l) {
                                Some(Some(pid)) => {
                                    state = "running".to_string();
                                    running_pid = Some(*pid);
                                    status_known = true;
                                }
                                Some(None) => {
                                    state = "loaded_not_running".to_string();
                                    status_known = true;
                                }
                                None => {
                                    state = "not_loaded".to_string();
                                    status_known = true;
                                }
                            }
                        } else {
                            state = "unknown".to_string();
                            status_known = false;
                        }
                    } else {
                        state = "unknown".to_string();
                        status_known = false;
                    }
                } else {
                    // LaunchDaemons: system built-ins are not probed; third-party
                    // daemons only when the adapter provided a print result.
                    if !is_apple {
                        if let Some(l) = label.as_deref() {
                            if let Some(pid_opt) = input.system_labels.get(l) {
                                status_known = true;
                                match pid_opt {
                                    Some(pid) => {
                                        state = "running".to_string();
                                        running_pid = Some(*pid);
                                    }
                                    None => state = "loaded_not_running".to_string(),
                                }
                            }
                        }
                    }
                }
            }
            // BTM disposition enrichment (enabled/disabled) for matching plist.
            let btm_status = btm_by_url.get(&path_str).cloned();
            if let Some(disp) = btm_status.as_deref() {
                if disp.contains("disabled") && state != "running" {
                    state = "disabled".to_string();
                    status_known = true;
                }
            }
            let attention = !attention_reasons.is_empty();
            let capability = if pd.builtin || pd.kind == "user_launch_agent" {
                "read_only"
            } else if pd.kind == "global_launch_agent"
                || (pd.kind == "system_launch_daemon" && !is_apple)
            {
                "requires_additional_privilege"
            } else {
                "read_only"
            };
            let action_hint = "reveal_file";
            let mut notes: Vec<String> = Vec::new();
            if pd.kind == "user_launch_agent" {
                notes.push(
                    "启动配置文件存在不代表服务已加载或正在运行；状态来自 launchctl 只读查询"
                        .to_string(),
                );
                notes.push(
                    "MuxLayer 不通过删除 plist 来禁用服务；请在应用内或系统设置中处理".to_string(),
                );
            }
            if is_apple {
                notes.push("Apple 系统组件，仅只读展示".to_string());
            }
            if attention && pd.system_required && !is_apple {
                notes.push(
                    "系统级配置需要管理员权限；请使用应用官方卸载器或系统设置处理".to_string(),
                );
            }
            let (signed, signer, team_id, _) = probe_program(
                input.home,
                Path::new(program.as_deref().unwrap_or(&path_str)),
                is_apple,
            );
            let id = fnv1a_hex(&["startup", pd.kind, &path_str]);
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            items.push(StartupItem {
                id,
                name,
                label,
                kind: pd.kind.to_string(),
                domain: pd.domain.to_string(),
                path: path_str,
                program,
                associated_app,
                bundle_id,
                app_installed,
                is_system: is_apple,
                signer,
                team_id,
                signed,
                state,
                status_known,
                running_pid,
                attention,
                attention_reasons,
                run_at_load: parsed.as_ref().and_then(|p| p.run_at_load),
                keep_alive: parsed.as_ref().and_then(|p| p.keep_alive),
                btm_status,
                launch_type: pd.launch_type.to_string(),
                capability: capability.to_string(),
                action_hint: action_hint.to_string(),
                notes,
            });
        }
    }

    // /Library/PrivilegedHelperTools entries not referenced by a daemon plist.
    if let Ok(rd) = fs::read_dir(&helper_dir) {
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            let path_str = path.to_string_lossy().into_owned();
            if !seen_paths.insert(path_str.clone()) {
                continue;
            }
            let already_referenced = items.iter().any(|i| {
                i.program
                    .as_deref()
                    .map(|p| p.starts_with(&path_str))
                    .unwrap_or(false)
            });
            if already_referenced {
                continue;
            }
            let is_apple = path_str.starts_with("/System/");
            let (signed, signer, team_id, _) = probe_program(input.home, &path, is_apple);
            let id = fnv1a_hex(&["startup", "privileged_helper", &path_str]);
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            items.push(StartupItem {
                id,
                name: name.clone(),
                label: None,
                kind: "privileged_helper".to_string(),
                domain: "system".to_string(),
                path: path_str,
                program: Some(path.to_string_lossy().into_owned()),
                associated_app: None,
                bundle_id: None,
                app_installed: None,
                is_system: is_apple,
                signer,
                team_id,
                signed,
                state: "unknown".to_string(),
                status_known: false,
                running_pid: None,
                attention: false,
                attention_reasons: Vec::new(),
                run_at_load: None,
                keep_alive: None,
                btm_status: None,
                launch_type: "helper".to_string(),
                capability: if is_apple {
                    "read_only".to_string()
                } else {
                    "requires_additional_privilege".to_string()
                },
                action_hint: "reveal_file".to_string(),
                notes: vec!["特权 Helper 通常由应用自身安装/卸载；请使用应用官方卸载器".to_string()],
            });
        }
    }

    // App-embedded components from installed apps.
    for app in input.installed_apps {
        if app.is_system {
            continue;
        }
        let bundle = Path::new(&app.path);
        let components: [(&str, &str, &str, &str); 4] = [
            (
                "Contents/Library/LaunchAgents",
                "app_launch_agent",
                "launch_agent",
                "read_only",
            ),
            (
                "Contents/Library/LaunchDaemons",
                "app_launch_daemon",
                "launch_daemon",
                "requires_additional_privilege",
            ),
            (
                "Contents/Library/LoginItems",
                "app_component",
                "login_item",
                "read_only",
            ),
            (
                "Contents/Library/SystemExtensions",
                "app_component",
                "system_extension",
                "requires_additional_privilege",
            ),
        ];
        for (rel, kind, launch_type, capability) in components {
            let dir = bundle.join(rel);
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name.starts_with('.') {
                    continue;
                }
                let path_str = path.to_string_lossy().into_owned();
                if !seen_paths.insert(path_str.clone()) {
                    continue;
                }
                let label = if launch_type == "login_item" {
                    None
                } else {
                    read_launchd_plist(&path).and_then(|p| p.label)
                };
                let state = if launch_type == "login_item" {
                    "unknown".to_string()
                } else if input.gui_status_known {
                    match label
                        .as_deref()
                        .and_then(|l| input.gui_labels.get(l).cloned())
                    {
                        Some(Some(pid)) => {
                            let _ = pid;
                            "running".to_string()
                        }
                        Some(None) => "loaded_not_running".to_string(),
                        None => "unknown".to_string(),
                    }
                } else {
                    "unknown".to_string()
                };
                let id = fnv1a_hex(&["startup", "app_component", &path_str]);
                if !seen_ids.insert(id.clone()) {
                    continue;
                }
                items.push(StartupItem {
                    id,
                    name: label
                        .clone()
                        .or_else(|| Some(name.trim_end_matches(".app").to_string()))
                        .unwrap_or(name),
                    label,
                    kind: kind.to_string(),
                    domain: "app".to_string(),
                    path: path_str,
                    program: None,
                    associated_app: Some(app.path.clone()),
                    bundle_id: app.bundle_id.clone(),
                    app_installed: Some(true),
                    is_system: false,
                    signer: app.signer.clone(),
                    team_id: app.team_id.clone(),
                    signed: app.signed,
                    state,
                    status_known: false,
                    running_pid: None,
                    attention: false,
                    attention_reasons: Vec::new(),
                    run_at_load: None,
                    keep_alive: None,
                    btm_status: None,
                    launch_type: launch_type.to_string(),
                    capability: capability.to_string(),
                    action_hint: "open_app".to_string(),
                    notes: vec![
                        "由应用随包提供的辅助组件；删除应用不代表服务已卸载，请使用官方卸载流程"
                            .to_string(),
                    ],
                });
            }
        }
    }

    // BTM login items (System Settings › General › Login Items).
    let mut login_item_count = 0u32;
    if input.btm_readable {
        let by_id: HashMap<&str, &BtmRecord> = input
            .btm_records
            .iter()
            .filter_map(|r| r.identifier.as_deref().map(|id| (id, r)))
            .collect();
        for rec in input.btm_records {
            if rec.item_type != "login item"
                && !rec.item_type.starts_with("background task")
                && rec.item_type != "agent"
            {
                continue;
            }
            let url = rec.url.clone().unwrap_or_default();
            let mut resolved = url.clone();
            if !url.starts_with('/') {
                if let Some(parent_id) = rec.parent_identifier.as_deref() {
                    if let Some(parent) = by_id.get(parent_id) {
                        if let Some(purl) = parent.url.as_deref() {
                            if purl.starts_with('/') {
                                resolved = format!("{}/{}", purl.trim_end_matches('/'), url);
                            }
                        }
                    }
                }
            }
            let mut attention_reasons: Vec<String> = Vec::new();
            if resolved.starts_with('/') {
                if !Path::new(&resolved).exists() {
                    attention_reasons.push("login_item_missing".to_string());
                }
            } else if resolved.is_empty() {
                if rec.identifier.is_none() {
                    attention_reasons.push("login_item_unknown".to_string());
                }
            } else {
                // Relative URL whose parent record was not present in the dump.
                attention_reasons.push("login_item_unknown".to_string());
            }
            let enabled = rec.disposition.iter().any(|d| d == "enabled")
                && !rec.disposition.iter().any(|d| d == "disallowed");
            let disabled = rec.disposition.iter().any(|d| d == "disabled");
            let state = if disabled {
                "disabled"
            } else if enabled {
                "enabled"
            } else {
                "unknown"
            };
            let disp = if rec.disposition.is_empty() {
                None
            } else {
                Some(rec.disposition.join(", "))
            };
            let id = fnv1a_hex(&[
                "startup",
                "login_item",
                rec.identifier.as_deref().unwrap_or(&url),
                &rec.bundle_id.clone().unwrap_or_default(),
            ]);
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            login_item_count += 1;
            items.push(StartupItem {
                id,
                name: rec
                    .name
                    .clone()
                    .or_else(|| rec.bundle_id.clone())
                    .or_else(|| rec.identifier.clone())
                    .unwrap_or_else(|| "Login Item".to_string()),
                label: rec.identifier.clone(),
                kind: "login_item".to_string(),
                domain: "login_items".to_string(),
                path: resolved.clone(),
                program: rec.executable_path.clone(),
                associated_app: if url.starts_with('/') { Some(url.clone()) } else { None },
                bundle_id: rec.bundle_id.clone(),
                app_installed: if resolved.starts_with('/') {
                    Some(Path::new(&resolved).exists())
                } else {
                    None
                },
                is_system: false,
                signer: rec.developer_name.clone(),
                team_id: rec.team_id.clone(),
                signed: None,
                state: state.to_string(),
                status_known: true,
                running_pid: None,
                attention: !attention_reasons.is_empty(),
                attention_reasons,
                run_at_load: None,
                keep_alive: None,
                btm_status: disp,
                launch_type: if rec.item_type == "login item" {
                    "login_item".to_string()
                } else {
                    rec.item_type.replace(' ', "_")
                },
                capability: "requires_system_settings".to_string(),
                action_hint: "open_login_items_settings".to_string(),
                notes: vec![
                    "系统登录项由 macOS Background Task Management 管理；请在 系统设置 › 通用 › 登录项与扩展 中开关"
                        .to_string(),
                ],
            });
        }
    } else {
        warnings.push("系统登录项需在 系统设置 › 通用 › 登录项与扩展 中查看；MuxLayer 不会以管理员权限读取登录项数据库".to_string());
    }

    // Sort: attention first, non-system before system, name.
    items.sort_by(|a, b| {
        b.attention
            .cmp(&a.attention)
            .then_with(|| a.is_system.cmp(&b.is_system))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut counts = StartupCounts {
        total: items.len() as u32,
        ..Default::default()
    };
    for it in &items {
        match it.state.as_str() {
            "running" => counts.running += 1,
            "loaded_not_running" => counts.loaded_not_running += 1,
            "not_loaded" => counts.not_loaded += 1,
            "orphan" => counts.orphan += 1,
            "target_missing" => counts.target_missing += 1,
            "invalid" => counts.invalid += 1,
            "enabled" => counts.enabled_login_items += 1,
            "disabled" => counts.disabled_login_items += 1,
            _ => counts.unknown += 1,
        }
        if it.attention {
            counts.attention += 1;
        }
        if it.is_system {
            counts.system_items += 1;
        }
        match it.kind.as_str() {
            "user_launch_agent" => counts.user_agents += 1,
            "global_launch_agent" | "system_launch_agent" | "app_launch_agent" => {
                counts.global_agents += 1
            }
            "system_launch_daemon" | "app_launch_daemon" | "privileged_helper" => {
                counts.daemons += 1
            }
            "app_component" => counts.app_components += 1,
            "login_item" => counts.login_items += 1,
            _ => {}
        }
    }
    let _ = login_item_count;

    StartupScan {
        scan_id: fnv1a_hex(&[
            "startupscan",
            &started_ms.to_string(),
            &items.len().to_string(),
        ]),
        scanned_at_ms: started_ms,
        duration_ms: started.elapsed().as_millis() as i64,
        items,
        counts,
        warnings,
        btm_readable: input.btm_readable,
        btm_record_count: input.btm_records.len(),
        gui_status_known: input.gui_status_known,
        capabilities: capability_matrix(),
        os_version: None,
    }
}

/// Management feasibility matrix required by R6 closure.
pub fn capability_matrix() -> Vec<CapabilityRow> {
    let status = |s: &str| s.to_string();
    vec![
        CapabilityRow {
            capability: "view_startup_items".into(),
            description_key: "cleanup.startup.cap.view".into(),
            applies_to: vec!["all".into()],
            status: status("supported"),
        },
        CapabilityRow {
            capability: "reveal_file_and_app".into(),
            description_key: "cleanup.startup.cap.reveal".into(),
            applies_to: vec!["all".into()],
            status: status("supported"),
        },
        CapabilityRow {
            capability: "open_login_items_settings".into(),
            description_key: "cleanup.startup.cap.loginItemSettings".into(),
            applies_to: vec!["login_item".into()],
            status: status("requires_system_settings"),
        },
        CapabilityRow {
            capability: "enable_disable_login_item".into(),
            description_key: "cleanup.startup.cap.toggleLoginItem".into(),
            applies_to: vec!["login_item".into(), "background_task".into()],
            status: status("requires_system_settings"),
        },
        CapabilityRow {
            capability: "enable_disable_user_launch_agent".into(),
            description_key: "cleanup.startup.cap.toggleUserAgent".into(),
            applies_to: vec!["user_launch_agent".into()],
            status: status("unsupported"),
        },
        CapabilityRow {
            capability: "remove_user_launch_agent_plist".into(),
            description_key: "cleanup.startup.cap.removeAgentPlist".into(),
            applies_to: vec!["user_launch_agent".into()],
            status: status("unsupported"),
        },
        CapabilityRow {
            capability: "manage_global_launch_agent_or_daemon".into(),
            description_key: "cleanup.startup.cap.globalDaemon".into(),
            applies_to: vec!["global_launch_agent".into(), "system_launch_daemon".into()],
            status: status("requires_additional_privilege"),
        },
        CapabilityRow {
            capability: "manage_privileged_helper".into(),
            description_key: "cleanup.startup.cap.privilegedHelper".into(),
            applies_to: vec!["privileged_helper".into(), "app_component".into()],
            status: status("requires_additional_privilege"),
        },
        CapabilityRow {
            capability: "manage_system_extension".into(),
            description_key: "cleanup.startup.cap.systemExtension".into(),
            applies_to: vec!["system_extension".into()],
            status: status("requires_system_settings"),
        },
    ]
}

/// Default System Settings deep link (open via `/usr/bin/open` in adapter).
pub fn login_items_settings_url(uid: u32) -> String {
    // macOS 13+ System Settings › General › Login Items & Extensions.
    format!("x-apple.systempreferences:com.apple.LoginItems-Settings.extension?uid={uid}")
}

/// Unused helper for tests: detect plain Apple system labels.
pub fn is_apple_label(label: &str) -> bool {
    label.to_ascii_lowercase().starts_with("com.apple.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_launchctl_list_and_print() {
        let list = "PID\tStatus\tLabel\n123\t0\tcom.example.agent\n-\t0\tcom.apple.foo\n";
        let map = parse_launchctl_list(list);
        assert_eq!(map.get("com.example.agent"), Some(&Some(123)));
        assert_eq!(map.get("com.apple.foo"), Some(&None));
        assert!(!map.contains_key("missing"));

        let print = "system/com.example.daemon = {\n\tactive count = 1\n\tstate = running\n\tpid = 456\n}\n";
        assert_eq!(
            parse_launchctl_print(print),
            Some(("running".to_string(), Some(456)))
        );
        let not_running = "state = not running\n";
        assert_eq!(
            parse_launchctl_print(not_running),
            Some(("not running".to_string(), None))
        );
    }

    #[test]
    fn parses_btm_dump_records() {
        let text = r#"
========================
 Records for UID -2 : FFFFSEE
========================

 Items:

 #1:
                 UUID: AAAA
                 Name: SomeApp
       Developer Name: Some Dev
      Team Identifier: TEAM123
                 Type: app (0x2)
                Flags: [  ] (0)
          Disposition: [enabled, allowed, not notified] (0x3)
           Identifier: 2.com.example.someapp
                  URL: /Applications/SomeApp.app
           Generation: 1
    Bundle Identifier: com.example.someapp

 #2:
                 UUID: BBBB
                 Name: SomeHelper
       Developer Name: Some Dev
      Team Identifier: TEAM123
                 Type: login item (0x4)
                Flags: [ sandboxed ] (0x40)
          Disposition: [disabled, disallowed, notified] (0x8)
           Identifier: 4.com.example.someapp.helper
                  URL: Contents/Library/LoginItems/SomeHelper.app
           Generation: 2
    Bundle Identifier: com.example.someapp.helper
    Parent Identifier: 2.com.example.someapp
"#;
        let records = parse_btm_dump(text);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].item_type, "app");
        assert_eq!(records[0].name.as_deref(), Some("SomeApp"));
        assert_eq!(records[0].url.as_deref(), Some("/Applications/SomeApp.app"));
        assert_eq!(records[1].item_type, "login item");
        assert_eq!(records[1].team_id.as_deref(), Some("TEAM123"));
        assert_eq!(
            records[1].disposition,
            vec!["disabled", "disallowed", "notified"]
        );
        assert_eq!(
            records[1].bundle_id.as_deref(),
            Some("com.example.someapp.helper")
        );
        assert_eq!(
            records[1].parent_identifier.as_deref(),
            Some("2.com.example.someapp")
        );
    }

    #[test]
    fn capability_matrix_covers_required_statuses() {
        let rows = capability_matrix();
        let statuses: HashSet<&str> = rows.iter().map(|r| r.status.as_str()).collect();
        for s in [
            "supported",
            "requires_system_settings",
            "requires_additional_privilege",
            "unsupported",
        ] {
            assert!(statuses.contains(s), "capability status {s} present");
        }
        assert!(
            rows.iter()
                .any(|r| r.capability == "remove_user_launch_agent_plist"
                    && r.status == "unsupported")
        );
    }
}
