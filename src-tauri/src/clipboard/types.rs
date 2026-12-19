use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardMode {
    Off,
    Running,
    Paused,
    Suspended,
    Faulted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    PlainText,
    Code,
    Url,
    HexColor,
    RichText,
    Image,
    FilePaths,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ClipboardCapabilities {
    pub supported: bool,
    pub platform_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ClipboardStatus {
    pub mode: ClipboardMode,
    pub recording_enabled: bool,
    pub failure_reason: Option<String>,
    pub history_revision: String,
    pub paused_until: Option<String>,
    pub capabilities: ClipboardCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ClipboardSettings {
    pub revision: u64,
    pub recording_enabled: bool,
    pub panel_rows: u8,
    pub theme: String,
    pub show_source: bool,
    pub record_images: bool,
    pub record_file_paths: bool,
    pub dedupe_enabled: bool,
    pub pin_after_use: bool,
    pub collapse_after_paste: bool,
    pub remember_last_group: bool,
    pub plain_text_default: bool,
    pub ignore_concealed: bool,
    pub ignore_transient: bool,
    pub ignored_apps: Vec<String>,
    pub max_entries: u32,
    pub max_bytes_mb: u32,
    pub retention_days: u32,
    pub pause_until: Option<String>,
    pub invoke_shortcut: String,
    pub pinned_panel: bool,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            revision: 1,
            recording_enabled: false,
            panel_rows: 4,
            theme: "system".into(),
            show_source: true,
            record_images: true,
            record_file_paths: true,
            dedupe_enabled: true,
            pin_after_use: true,
            collapse_after_paste: true,
            remember_last_group: false,
            plain_text_default: false,
            ignore_concealed: false,
            ignore_transient: true,
            ignored_apps: Vec::new(),
            max_entries: 300,
            max_bytes_mb: 100,
            retention_days: 7,
            pause_until: None,
            invoke_shortcut: default_invoke_shortcut(),
            pinned_panel: false,
        }
    }
}

pub fn default_invoke_shortcut() -> String {
    #[cfg(target_os = "macos")]
    {
        "Control+Command+V".into()
    }
    #[cfg(target_os = "windows")]
    {
        "Control+Alt+V".into()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        String::new()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct ClipboardSettingsPatch {
    pub expected_revision: Option<u64>,
    pub recording_enabled: Option<bool>,
    pub panel_rows: Option<u8>,
    pub theme: Option<String>,
    pub show_source: Option<bool>,
    pub record_images: Option<bool>,
    pub record_file_paths: Option<bool>,
    pub dedupe_enabled: Option<bool>,
    pub pin_after_use: Option<bool>,
    pub collapse_after_paste: Option<bool>,
    pub remember_last_group: Option<bool>,
    pub plain_text_default: Option<bool>,
    pub ignore_concealed: Option<bool>,
    pub ignore_transient: Option<bool>,
    pub ignored_apps: Option<Vec<String>>,
    pub max_entries: Option<u32>,
    pub max_bytes_mb: Option<u32>,
    pub retention_days: Option<u32>,
    pub pause_until: Option<Option<String>>,
    pub invoke_shortcut: Option<String>,
    pub pinned_panel: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HistoryCard {
    pub id: String,
    pub revision: u64,
    pub kind: EntryKind,
    pub preview: String,
    pub source_app: Option<String>,
    pub favorite: bool,
    pub created_at: String,
    pub copied_at: String,
    pub size_bytes: u64,
    pub thumb_ref: Option<String>,
    pub meta_line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HistoryPage {
    pub revision: String,
    pub items: Vec<HistoryCard>,
    pub next_cursor: Option<String>,
    pub total_estimate: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HistoryPageQuery {
    pub session: String,
    pub query_id: u64,
    pub group: String,
    pub search: String,
    pub kind_filter: String,
    pub cursor: Option<String>,
    pub limit: u32,
    pub revision: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PerformAction {
    Paste,
    PastePlain,
    CopyOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PerformRequest {
    pub session: String,
    pub write_id: String,
    pub entry_ids: Vec<String>,
    pub revisions: Vec<u64>,
    pub action: PerformAction,
    pub draft: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PerformOutcome {
    Copied,
    Dispatched,
    Changed,
    Unavailable,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PerformResult {
    pub outcome: PerformOutcome,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct StorageStats {
    pub entry_count: u64,
    pub favorite_count: u64,
    pub billed_bytes: u64,
    pub disk_bytes: u64,
}
