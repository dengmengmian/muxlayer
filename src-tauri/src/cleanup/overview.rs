//! Read-only overview aggregation for the Cleanup landing page.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::errors::AppError;

use muxlayer_cleanup::disk::VolumeInfo;
use muxlayer_cleanup::rules::TrashInfo;

use super::manager::CleanupManager;
use super::store::{self, HistorySummary};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModuleStatus {
    pub loaded: bool,
    pub stale: bool,
    pub last_scan_at_ms: Option<i64>,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewView {
    pub volume: Option<VolumeInfo>,
    pub quarantine_count: u32,
    pub quarantine_bytes: u64,
    pub trash: TrashInfo,
    pub recent_history: Vec<HistorySummary>,
    pub apps: ModuleStatus,
    pub apps_count: u32,
    pub smart: ModuleStatus,
    pub smart_default_bytes: u64,
    pub smart_selectable_bytes: u64,
    pub smart_default_count: u32,
    pub smart_item_count: u32,
    pub disk_scan: ModuleStatus,
    pub disk_root: Option<String>,
    pub disk_total_allocated_bytes: u64,
    pub disk_inaccessible: u64,
    pub large: ModuleStatus,
    pub large_total_found: u32,
    pub dupes: ModuleStatus,
    pub dupes_groups: u32,
    pub dupes_reclaimable_bytes: u64,
    pub startup: ModuleStatus,
    pub startup_total: u32,
    pub startup_attention: u32,
    pub dev_snapshot_saved_at: Option<String>,
    pub protections_count: u32,
    pub generation: u64,
    pub warnings: Vec<String>,
}

pub fn overview(manager: &Arc<CleanupManager>) -> Result<OverviewView, AppError> {
    let shared = &manager.shared;
    let gen = shared.generation();
    let volume = muxlayer_cleanup::disk::volume_info(&shared.home);
    let (quarantine_count, quarantine_bytes) = super::fileplans::quarantine_overview(shared);
    let trash = muxlayer_cleanup::rules::trash_info(&shared.home);
    let recent_history = shared.with_conn(|c| store::list_history(c, 6))?;
    let dev_snapshot_saved_at = shared
        .with_conn(store::load_scan_snapshot)
        .ok()
        .flatten()
        .map(|s| s.saved_at);
    let protections_count = shared.load_rules().map(|r| r.len() as u32).unwrap_or(0);

    // Apps
    let apps_view = super::apps_api::apps_view(shared)?;
    let apps = ModuleStatus {
        loaded: apps_view.loaded,
        stale: apps_view.stale,
        last_scan_at_ms: apps_view.scanned_at_ms,
        state: if apps_view.loaded {
            "ready".to_string()
        } else {
            "idle".to_string()
        },
    };

    // Smart
    let smart_view = super::smart_api::smart_view(shared)?;
    let smart_scan = smart_view.scan.as_ref();
    let smart = ModuleStatus {
        loaded: smart_scan.is_some(),
        stale: smart_view.stale,
        last_scan_at_ms: smart_scan.map(|s| s.scanned_at_ms),
        state: smart_view.job.state.clone(),
    };

    // Disk
    let disk_state = super::diskj::disk_state(shared)?;
    let disk_scan = ModuleStatus {
        loaded: disk_state.meta.is_some(),
        stale: disk_state.stale,
        last_scan_at_ms: disk_state.meta.as_ref().map(|m| m.scanned_at_ms),
        state: disk_state.job.state.clone(),
    };

    // Large
    let large_view = super::largej::large_view(shared, None)?;
    let large = ModuleStatus {
        loaded: large_view.loaded,
        stale: large_view.stale,
        last_scan_at_ms: if large_view.loaded {
            Some(large_view.scanned_at_ms)
        } else {
            None
        },
        state: large_view.job.state.clone(),
    };

    // Dupes
    let dupes_view = super::dupesj::dupes_view(shared, 0, 1, None)?;
    let dupes = ModuleStatus {
        loaded: dupes_view.loaded,
        stale: dupes_view.stale,
        last_scan_at_ms: if dupes_view.loaded {
            Some(dupes_view.scanned_at_ms)
        } else {
            None
        },
        state: dupes_view.job.state.clone(),
    };

    // Startup
    let startup_last = super::startupj::startup_last(shared)?;
    let startup = ModuleStatus {
        loaded: startup_last.is_some(),
        stale: startup_last.as_ref().map(|s| s.stale).unwrap_or(false),
        last_scan_at_ms: startup_last.as_ref().map(|s| s.scan.scanned_at_ms),
        state: if startup_last.is_some() {
            "ready".to_string()
        } else {
            "idle".to_string()
        },
    };

    let mut warnings: Vec<String> = Vec::new();
    if trash.exists && !trash.accessible {
        warnings.push("废纸篓内容不可完全读取（可能包含受保护项目）".to_string());
    }
    if !apps_view.running_known && apps_view.loaded {
        warnings.push("无法确认运行中的应用状态，相关清理将默认不勾选".to_string());
    }
    if let Some(v) = &volume {
        if v.read_only {
            warnings.push("当前卷为只读挂载，清理操作可能受限".to_string());
        }
    }

    Ok(OverviewView {
        volume,
        quarantine_count,
        quarantine_bytes,
        trash,
        recent_history,
        apps,
        apps_count: apps_view.apps.len() as u32,
        smart,
        smart_default_bytes: smart_scan.map(|s| s.default_bytes).unwrap_or(0),
        smart_selectable_bytes: smart_scan.map(|s| s.selectable_bytes).unwrap_or(0),
        smart_default_count: smart_scan
            .map(|s| s.items.iter().filter(|i| i.default_selected).count() as u32)
            .unwrap_or(0),
        smart_item_count: smart_scan.map(|s| s.items.len() as u32).unwrap_or(0),
        disk_scan,
        disk_root: disk_state.meta.as_ref().map(|m| m.root.clone()),
        disk_total_allocated_bytes: disk_state
            .meta
            .as_ref()
            .map(|m| m.total_allocated_bytes)
            .unwrap_or(0),
        disk_inaccessible: disk_state
            .meta
            .as_ref()
            .map(|m| m.inaccessible_dirs)
            .unwrap_or(0),
        large,
        large_total_found: large_view.total_found,
        dupes,
        dupes_groups: dupes_view.total_groups as u32,
        dupes_reclaimable_bytes: dupes_view.reclaimable_estimated_bytes,
        startup,
        startup_total: startup_last
            .as_ref()
            .map(|s| s.scan.counts.total)
            .unwrap_or(0),
        startup_attention: startup_last
            .as_ref()
            .map(|s| s.scan.counts.attention)
            .unwrap_or(0),
        dev_snapshot_saved_at,
        protections_count,
        generation: gen,
        warnings,
    })
}
