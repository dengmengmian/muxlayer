use tauri::AppHandle;
use tauri_specta::Event;

use crate::app::events::{
    ClipboardHistoryChanged, ClipboardPreferencesChanged, ClipboardStateChanged,
};

pub fn history_changed(app: &AppHandle, revision: &str) {
    let payload = ClipboardHistoryChanged {
        revision: revision.to_string(),
    };
    let _ = payload.emit_to(app, "clipboard");
    let _ = payload.emit_to(app, "clipboard-settings");
}

// The panel is already fetching the new revision on open.
pub fn history_changed_in_settings(app: &AppHandle, revision: &str) {
    let payload = ClipboardHistoryChanged {
        revision: revision.to_string(),
    };
    let _ = payload.emit_to(app, "clipboard-settings");
}

pub fn preferences_changed(app: &AppHandle, revision: u64) {
    let payload = ClipboardPreferencesChanged { revision };
    let _ = payload.emit_to(app, "main");
    let _ = payload.emit_to(app, "clipboard");
    let _ = payload.emit_to(app, "clipboard-settings");
}

pub fn state_changed(app: &AppHandle, mode: &str) {
    let payload = ClipboardStateChanged {
        mode: mode.to_string(),
    };
    let _ = payload.emit_to(app, "clipboard");
    let _ = payload.emit_to(app, "clipboard-settings");
}
