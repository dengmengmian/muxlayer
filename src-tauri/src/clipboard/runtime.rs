use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use super::crypto::{load_or_create_master_key, ClipboardCipher};
use super::platform::{
    clipboard_supported, read_change_count, read_clipboard, write_text_to_clipboard,
};
use super::settings_file::{load_settings, save_settings};
use super::store::{ClipboardStore, StoredPayload};
use super::types::{
    ClipboardCapabilities, ClipboardMode, ClipboardSettings, ClipboardSettingsPatch,
    ClipboardStatus, HistoryPage, HistoryPageQuery, PerformAction, PerformOutcome, PerformRequest,
    PerformResult, StorageStats,
};
use super::window;
use crate::errors::AppError;

const POLL_MS: u64 = 800;

pub struct ClipboardRuntime {
    inner: Mutex<RuntimeState>,
    shutdown: AtomicBool,
    generation: AtomicU64,
}

struct RuntimeState {
    dir: PathBuf,
    settings: ClipboardSettings,
    mode: ClipboardMode,
    failure_reason: Option<String>,
    store: Option<ClipboardStore>,
    last_sequence: u32,
    owned_sequence: Option<u32>,
    poll_running: bool,
}

impl ClipboardRuntime {
    pub fn new(dir: PathBuf) -> Result<Self, AppError> {
        let settings = load_settings(&dir)?;
        let store = if settings.recording_enabled {
            Some(open_store(&dir)?)
        } else {
            None
        };
        let mode = if settings.recording_enabled {
            ClipboardMode::Running
        } else {
            ClipboardMode::Off
        };
        Ok(Self {
            inner: Mutex::new(RuntimeState {
                dir,
                settings,
                mode,
                failure_reason: None,
                store,
                last_sequence: read_change_count(),
                owned_sequence: None,
                poll_running: false,
            }),
            shutdown: AtomicBool::new(false),
            generation: AtomicU64::new(1),
        })
    }

    pub fn start(self: Arc<Self>, app: &AppHandle) -> Result<(), AppError> {
        self.register_shortcuts(app)?;
        self.ensure_poll(app);
        Ok(())
    }

    pub fn status(&self) -> Result<ClipboardStatus, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let revision = state
            .store
            .as_ref()
            .map(|s| s.history_revision())
            .transpose()?
            .unwrap_or_else(|| "0".into());
        Ok(ClipboardStatus {
            mode: state.mode,
            recording_enabled: state.settings.recording_enabled,
            failure_reason: state.failure_reason.clone(),
            history_revision: revision,
            paused_until: state.settings.pause_until.clone(),
            capabilities: ClipboardCapabilities {
                supported: clipboard_supported(),
                platform_reason: if clipboard_supported() {
                    None
                } else {
                    Some("Linux desktop build does not expose clipboard history".into())
                },
            },
        })
    }

    pub fn read_settings(&self) -> Result<ClipboardSettings, AppError> {
        Ok(self.inner.lock().map_err(lock_err)?.settings.clone())
    }

    pub fn apply_settings(
        self: &Arc<Self>,
        patch: ClipboardSettingsPatch,
        app: &AppHandle,
    ) -> Result<ClipboardSettings, AppError> {
        {
            let mut state = self.inner.lock().map_err(lock_err)?;
            if let Some(expected) = patch.expected_revision {
                if expected != state.settings.revision {
                    return Err(AppError::new(
                        "clipboard_conflict",
                        "settings revision conflict",
                    ));
                }
            }
            let mut next = state.settings.clone();
            apply_patch(&mut next, &patch);
            next.revision = next.revision.saturating_add(1);
            save_settings(&state.dir, &next)?;
            state.settings = next;
            if state.settings.recording_enabled {
                if state.store.is_none() {
                    state.store = Some(open_store(&state.dir)?);
                }
                state.mode = ClipboardMode::Running;
            } else {
                state.mode = ClipboardMode::Off;
                state.store = None;
            }
        }
        self.register_shortcuts(app)?;
        self.ensure_poll(app);
        self.read_settings()
    }

    pub fn history_page(&self, query: HistoryPageQuery) -> Result<HistoryPage, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        let favorite_only = query.group == "favorites";
        store.page(
            query.search.trim(),
            favorite_only,
            query.limit.min(30),
            query.cursor.as_deref(),
        )
    }

    pub fn perform(&self, req: PerformRequest) -> Result<PerformResult, AppError> {
        let text = {
            let state = self.inner.lock().map_err(lock_err)?;
            let store = state
                .store
                .as_ref()
                .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
            let id = req
                .entry_ids
                .first()
                .ok_or_else(|| AppError::new("clipboard_perform", "no entry selected"))?;
            let bytes = store.decrypt_payload(id)?;
            String::from_utf8(bytes)
                .map_err(|e| AppError::new("clipboard_perform", e.to_string()))?
        };
        let written =
            write_text_to_clipboard(&text).map_err(|e| AppError::new("clipboard_perform", e))?;
        self.note_owned_write(written);
        Ok(PerformResult {
            outcome: PerformOutcome::Copied,
            message: if matches!(req.action, PerformAction::CopyOnly) {
                None
            } else {
                Some("已复制到剪贴板，可在目标应用粘贴".into())
            },
        })
    }

    pub fn storage_stats(&self) -> Result<StorageStats, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        store.stats()
    }

    pub fn toggle_panel(&self, app: &AppHandle) {
        window::toggle_clipboard_panel(app);
    }

    pub fn open_settings(&self, app: &AppHandle) -> Result<(), AppError> {
        window::open_clipboard_settings(app).map_err(|e| AppError::new("clipboard_window", e))
    }

    pub fn stop_all(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut state) = self.inner.lock() {
            state.store = None;
            state.mode = ClipboardMode::Off;
            state.poll_running = false;
        }
    }

    pub fn ensure_poll(self: &Arc<Self>, _app: &AppHandle) {
        let should_run = {
            let state = self.inner.lock().ok();
            state
                .map(|s| s.settings.recording_enabled && !s.poll_running)
                .unwrap_or(false)
        };
        if !should_run {
            return;
        }
        if let Ok(mut state) = self.inner.lock() {
            state.poll_running = true;
        }
        let runtime = Arc::clone(self);
        let gen = self.generation.load(Ordering::SeqCst);
        tauri::async_runtime::spawn(async move {
            runtime.poll_loop(gen).await;
        });
    }

    async fn poll_loop(self: Arc<Self>, start_gen: u64) {
        while !self.shutdown.load(Ordering::SeqCst)
            && self.generation.load(Ordering::SeqCst) == start_gen
        {
            tokio::time::sleep(std::time::Duration::from_millis(POLL_MS)).await;
            let _ = self.tick_capture();
        }
        if let Ok(mut state) = self.inner.lock() {
            state.poll_running = false;
        }
    }

    fn tick_capture(&self) -> Result<(), AppError> {
        let current = read_change_count();
        let capture = {
            let mut state = self.inner.lock().map_err(lock_err)?;
            if state.mode != ClipboardMode::Running || current == state.last_sequence {
                return Ok(());
            }
            state.last_sequence = current;
            if state.owned_sequence == Some(current) {
                return Ok(());
            }
            let settings = state.settings.clone();
            let Some(item) = read_clipboard(settings.ignore_transient, settings.ignore_concealed)
            else {
                return Ok(());
            };
            if item.skip_reason.is_some() || item.bytes.is_empty() {
                return Ok(());
            }
            let store = state
                .store
                .as_mut()
                .ok_or_else(|| AppError::new("clipboard_off", "store missing"))?;
            store.insert_capture(
                StoredPayload {
                    kind: item.kind,
                    plain: item.bytes,
                    source_app: item.source_app,
                },
                settings.dedupe_enabled,
                settings.max_entries,
            )?;
            None::<()>
        };
        let _ = capture;
        Ok(())
    }

    fn note_owned_write(&self, seq: u32) {
        if let Ok(mut state) = self.inner.lock() {
            state.owned_sequence = Some(seq);
            state.last_sequence = seq;
        }
    }

    fn register_shortcuts(self: &Arc<Self>, app: &AppHandle) -> Result<(), AppError> {
        if !clipboard_supported() {
            return Ok(());
        }
        let settings = self.read_settings()?;
        let shortcuts = app.global_shortcut();
        shortcuts
            .unregister_all()
            .map_err(|e| AppError::new("clipboard_shortcut", e.to_string()))?;
        if settings.invoke_shortcut.is_empty() {
            return Ok(());
        }
        let shortcut: Shortcut = settings
            .invoke_shortcut
            .parse()
            .map_err(|e| AppError::new("clipboard_shortcut", format!("bad shortcut: {e}")))?;
        let runtime = Arc::clone(self);
        shortcuts
            .on_shortcut(shortcut, move |app, _shortcut, event| {
                if event.state != ShortcutState::Pressed {
                    return;
                }
                runtime.toggle_panel(app);
            })
            .map_err(|e| AppError::new("clipboard_shortcut", e.to_string()))?;
        eprintln!(
            "[clipboard] global shortcut active: {} (recording={})",
            settings.invoke_shortcut, settings.recording_enabled
        );
        Ok(())
    }
}

fn open_store(dir: &std::path::Path) -> Result<ClipboardStore, AppError> {
    let key = load_or_create_master_key("muxlayer-clipboard", "master")?;
    let cipher = ClipboardCipher::from_key_bytes(key);
    ClipboardStore::open(dir, cipher)
}

fn apply_patch(settings: &mut ClipboardSettings, patch: &ClipboardSettingsPatch) {
    macro_rules! set {
        ($field:ident) => {
            if let Some(v) = patch.$field {
                settings.$field = v;
            }
        };
        ($field:ident, String) => {
            if let Some(ref v) = patch.$field {
                settings.$field = v.clone();
            }
        };
    }
    set!(recording_enabled);
    set!(panel_rows);
    set!(theme, String);
    set!(show_source);
    set!(record_images);
    set!(record_file_paths);
    set!(dedupe_enabled);
    set!(pin_after_use);
    set!(collapse_after_paste);
    set!(remember_last_group);
    set!(plain_text_default);
    set!(ignore_concealed);
    set!(ignore_transient);
    set!(max_entries);
    set!(max_bytes_mb);
    set!(retention_days);
    set!(invoke_shortcut, String);
    set!(pinned_panel);
    if let Some(apps) = patch.ignored_apps.clone() {
        settings.ignored_apps = apps;
    }
    if let Some(pause) = patch.pause_until.clone() {
        settings.pause_until = pause;
    }
}

fn lock_err<T: std::fmt::Display>(_e: T) -> AppError {
    AppError::new("clipboard_runtime", "state lock poisoned")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri_plugin_global_shortcut::Shortcut;
    use tempfile::TempDir;

    #[test]
    fn default_invoke_shortcut_parses() {
        let s = crate::clipboard::types::default_invoke_shortcut();
        assert!(!s.is_empty());
        let _: Shortcut = s.parse().expect("invoke shortcut must parse for global-hotkey");
    }

    #[test]
    fn runtime_starts_off_by_default() {
        let dir = TempDir::new().unwrap();
        let runtime = ClipboardRuntime::new(dir.path().to_path_buf()).unwrap();
        let status = runtime.status().unwrap();
        assert_eq!(status.mode, ClipboardMode::Off);
        assert!(!status.recording_enabled);
    }
}
