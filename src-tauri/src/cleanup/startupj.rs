//! R6 desktop adapter: read-only startup item discovery. Never invokes
//! `sfltool` or any privileged tool; no service is modified.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;

use muxlayer_cleanup::startup::{scan_startup, StartupInput, StartupScan};

use super::manager::CleanupManager;
use super::platform;
use super::shared::CleanupShared;

#[derive(Default)]
pub struct StartupCache {
    pub last: Mutex<Option<(StartupScan, u64)>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupView {
    pub scan: StartupScan,
    pub stale: bool,
    pub generation: u64,
    pub uid: u32,
    pub login_items_guidance_only: bool,
}

/// Discover startup items (read-only, no admin prompts). System Settings
/// login items are surfaced as guidance only because macOS exposes no
/// non-privileged API and `sfltool` would prompt for administrator access.
pub fn startup_scan(manager: &Arc<CleanupManager>) -> Result<StartupView, AppError> {
    let _consumer = muxlayer_cleanup::access::ConsumerGuard::enter(
        muxlayer_cleanup::access::ScanConsumer::Application,
    );
    let _proc_guard = muxlayer_cleanup::proc::ProcessContextGuard::new(
        muxlayer_cleanup::proc::ProcessContext {
            phase: "startup_scan".to_string(),
            reason: "startup_discovery".to_string(),
            ..Default::default()
        },
    );
    let shared = &manager.shared;
    // Ensure installed apps list for app-embedded component discovery.
    let apps_loaded = super::apps_api::apps_view(shared)
        .map(|v| v.loaded && !v.stale)
        .unwrap_or(false);
    if !apps_loaded {
        if let Err(e) = super::apps_api::refresh_apps_for_scan(manager) {
            eprintln!("[cleanup] startup app refresh failed: {}", e.message);
        }
    }
    let snap = shared.apps.lock().ok().and_then(|g| {
        g.as_ref()
            .and_then(|c| c.snapshot.lock().ok().and_then(|s| s.clone()))
    });
    let installed = snap.map(|s| s.apps).unwrap_or_default();
    let (gui_labels, gui_status_known) = platform::launchctl_list_gui();
    // Probe third-party /Library/LaunchDaemons labels read-only via
    // `launchctl print system/<label>` (non-privileged, no prompts, bounded).
    let mut system_labels: HashMap<String, Option<i64>> = HashMap::new();
    let global_lib = std::path::Path::new("/Library/LaunchDaemons");
    if let Ok(rd) = std::fs::read_dir(global_lib) {
        let mut labels: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().map(|x| x == "plist").unwrap_or(false) {
                    p.file_stem().map(|s| s.to_string_lossy().into_owned())
                } else {
                    None
                }
            })
            .filter(|l| !l.to_ascii_lowercase().starts_with("com.apple."))
            .collect();
        labels.sort();
        labels.truncate(40);
        // Probe with bounded parallelism (4 workers) instead of serializing
        // up to 40 subprocess calls.
        if !labels.is_empty() {
            let workers = labels.len().min(4);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let (tx, rx) = std::sync::mpsc::channel::<(String, Option<i64>)>();
            let startup_ctx = muxlayer_cleanup::proc::capture_context();
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    let tx = tx.clone();
                    let next = &next;
                    let labels = &labels;
                    let worker_ctx = startup_ctx.clone();
                    scope.spawn(move || {
                        muxlayer_cleanup::proc::with_process_context(worker_ctx, || loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let Some(label) = labels.get(i) else {
                                break;
                            };
                            if let Some(pid) = platform::launchctl_print_system(label) {
                                let _ = tx.send((label.clone(), pid));
                            }
                        })
                    });
                }
            });
            drop(tx);
            // Some(None) = probe answered, daemon not running.
            for (label, pid) in rx {
                system_labels.insert(label, pid);
            }
        }
    }
    let uid = platform::current_uid();
    let generation = shared.generation();
    let mut scan = scan_startup(&StartupInput {
        home: &shared.home,
        gui_labels: &gui_labels,
        gui_status_known,
        system_labels: &system_labels,
        // NEVER invoke sfltool: login items are guidance-only in this version.
        btm_records: &[],
        btm_readable: false,
        installed_apps: &installed,
        include_system_builtins: true,
        global_library_dir: None,
        system_library_dir: None,
        privileged_helper_dir: None,
        probe_tools: true,
        uid,
    });
    scan.os_version = platform::os_version();
    if let Ok(mut last) = shared
        .startup
        .lock()
        .map_err(|_| AppError::internal("启动项状态不可用"))?
        .get_or_insert_with(StartupCache::default)
        .last
        .lock()
    {
        *last = Some((scan.clone(), generation));
    }
    Ok(StartupView {
        scan,
        stale: false,
        generation,
        uid,
        login_items_guidance_only: true,
    })
}

pub fn startup_last(shared: &CleanupShared) -> Result<Option<StartupView>, AppError> {
    let slot = shared
        .startup
        .lock()
        .map_err(|_| AppError::internal("启动项状态不可用"))?;
    let last = slot
        .as_ref()
        .and_then(|c| c.last.lock().ok().and_then(|l| l.clone()));
    match last {
        Some((scan, gen)) => Ok(Some(StartupView {
            stale: shared.is_stale(gen),
            scan,
            generation: gen,
            uid: platform::current_uid(),
            login_items_guidance_only: true,
        })),
        None => Ok(None),
    }
}

/// Capability matrix exposed even before the first scan (R6 feasibility).
pub fn startup_capabilities() -> Vec<muxlayer_cleanup::startup::CapabilityRow> {
    muxlayer_cleanup::startup::capability_matrix()
}

pub fn open_login_items_settings() -> Result<(), AppError> {
    platform::open_login_items_settings(platform::current_uid())
}
