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
    // Enter 后能否向原应用自动派发粘贴（macOS 依赖辅助功能）。
    pub paste_auto_available: bool,
    pub paste_auto_hint: Option<String>,
}

fn default_card_size() -> u8 {
    4
}
fn default_card_width() -> u16 {
    232
}
fn default_card_height() -> u16 {
    140
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ClipboardSettings {
    pub revision: u64,
    pub recording_enabled: bool,
    // Older settings only contain panel_rows. A zero height keeps that preference.
    pub panel_rows: u8,
    #[serde(default)]
    pub panel_height: u32,
    #[serde(default = "default_card_size")]
    pub card_size: u8,
    #[serde(default = "default_card_width")]
    pub card_width: u16,
    #[serde(default = "default_card_height")]
    pub card_height: u16,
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
    #[serde(default)]
    pub shortcut_takeover: bool,
    pub pinned_panel: bool,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            revision: 1,
            recording_enabled: true,
            panel_rows: 1,
            panel_height: 329,
            card_size: default_card_size(),
            card_width: default_card_width(),
            card_height: default_card_height(),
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
            shortcut_takeover: false,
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
    pub panel_height: Option<u32>,
    pub card_size: Option<u8>,
    pub card_width: Option<u16>,
    pub card_height: Option<u16>,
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
    pub shortcut_takeover: Option<bool>,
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
    pub group_ids: Vec<String>,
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
    // 因预览内容损坏而跳过的条目数。
    pub skipped_corrupt: u32,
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
pub struct PanelState {
    pub visible: bool,
    pub focused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PanelChrome {
    pub columns: u32,
    pub row_height: f64,
    pub panel_rows: u8,
    pub visible_rows: u8,
    pub panel_width: f64,
    pub panel_height: f64,
    pub min_height: f64,
    pub max_height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PanelChromeQuery {
    pub visible_items: Option<u32>,
    pub card_size: Option<u8>,
    pub card_width: Option<u16>,
    pub card_height: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct StorageStats {
    pub entry_count: u64,
    pub favorite_count: u64,
    pub billed_bytes: u64,
    pub disk_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HistoryPreviewQuery {
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HistoryPreview {
    pub id: String,
    pub revision: u64,
    pub kind: EntryKind,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ClipboardGroupView {
    pub id: String,
    pub color: Option<u8>,
    pub name: String,
    pub rank: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MutateOp {
    EditEntry {
        entry_id: String,
        revision: u64,
        text: String,
    },
    ToggleFavorite {
        entry_ids: Vec<String>,
    },
    DeleteEntries {
        entry_ids: Vec<String>,
    },
    UndoDelete,
    CreateGroup {
        name: String,
    },
    RenameGroup {
        group_id: String,
        name: String,
    },
    SetGroupColor {
        group_id: String,
        color: u8,
    },
    DeleteGroup {
        group_id: String,
    },
    AddToGroup {
        group_id: String,
        entry_ids: Vec<String>,
    },
    MoveToGroup {
        entry_id: String,
        group_id: Option<String>,
    },
    RemoveFromGroup {
        group_id: String,
        entry_ids: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MutateRequest {
    pub expected_history_revision: Option<String>,
    pub body: MutateOp,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MutateResult {
    pub history_revision: String,
    pub undo_token: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CleanupScope {
    #[serde(rename = "older_than_10m")]
    OlderThan10m,
    #[serde(rename = "older_than_1h")]
    OlderThan1h,
    #[serde(rename = "older_than_3h")]
    OlderThan3h,
    #[serde(rename = "older_than_6h")]
    OlderThan6h,
    #[serde(rename = "older_than_1d")]
    OlderThan1d,
    BeforeToday,
    #[serde(rename = "older_than_5d")]
    OlderThan5d,
    #[serde(rename = "older_than_15d")]
    OlderThan15d,
    #[serde(rename = "older_than_30d")]
    OlderThan30d,
    #[serde(rename = "last_10m")]
    Last10m,
    #[serde(rename = "last_1h")]
    Last1h,
    Today,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CleanupPreviewRequest {
    pub scope: CleanupScope,
    pub include_favorites: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CleanupPreview {
    pub token: String,
    pub affected_entries: u64,
    pub affected_favorites: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CleanupConfirmRequest {
    pub token: String,
}
