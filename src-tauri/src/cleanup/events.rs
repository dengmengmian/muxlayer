//! Typed cleanup events (registered in `lib.rs::build_specta` collect_events).
//! Event payloads contain ids, numbers and short paths only — never file
//! contents, secrets or environment data.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event;

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct CleanupScanProgress {
    pub job_id: String,
    pub scan_id: String,
    pub generation: u64,
    pub phase: String,
    pub entries_scanned: u64,
    pub projects_found: u32,
    pub candidates_found: u32,
    pub permission_denied: u64,
    pub errors_total: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct CleanupScanFinished {
    pub job_id: String,
    pub scan_id: String,
    pub generation: u64,
    pub state: String,
    pub projects: u32,
    pub candidates: u32,
    pub incomplete: bool,
    pub permission_denied: u64,
    pub errors_total: u64,
    pub elapsed_ms: u64,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct CleanupPlanProgress {
    pub plan_id: String,
    pub done_items: u32,
    pub total_items: u32,
    pub completed_items: u32,
    pub skipped_items: u32,
    pub failed_items: u32,
    pub freed_bytes: u64,
    pub current_project: Option<String>,
    pub current_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct CleanupPlanFinished {
    pub plan_id: String,
    pub status: String,
    pub freed_bytes: u64,
    pub skipped_bytes: u64,
    pub failed_bytes: u64,
    pub completed_items: u32,
    pub failed_items: u32,
    pub cancelled: bool,
    pub history_id: String,
    pub history_error: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct CleanupIndexUpdated {
    pub job_id: String,
    pub generation: i64,
    pub files: u64,
    pub allocated_bytes: u64,
}
