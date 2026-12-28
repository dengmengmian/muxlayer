use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::shortcuts::{self, Target};
use tauri::{AppHandle, Manager};

use super::notify;
use super::paste_session;
use super::platform::{
    clipboard_supported, dispatch_paste_to_target, paste_dispatch_status, read_change_count,
    read_clipboard, write_text_to_clipboard,
};
use super::settings_file::{load_settings, save_settings};
use super::store::{ClipboardStore, StoredPayload};
use super::types::{
    CleanupConfirmRequest, CleanupPreview, CleanupPreviewRequest, ClipboardCapabilities,
    ClipboardGroupView, ClipboardMode, ClipboardSettings, ClipboardSettingsPatch, ClipboardStatus,
    EntryKind, HistoryPage, HistoryPageQuery, HistoryPreview, HistoryPreviewQuery, MutateRequest,
    MutateResult, PerformAction, PerformOutcome, PerformRequest, PerformResult, StorageStats,
};
use super::window;
use crate::errors::AppError;

const POLL_MS: u64 = 800;

pub struct ClipboardRuntime {
    inner: Mutex<RuntimeState>,
    shutdown: AtomicBool,
    generation: AtomicU64,
    wake: tokio::sync::Notify,
    capture: tokio::sync::Mutex<()>,
}

struct RuntimeState {
    dir: PathBuf,
    settings: ClipboardSettings,
    mode: ClipboardMode,
    failure_reason: Option<String>,
    store: Option<Arc<ClipboardStore>>,
    last_sequence: u32,
    owned_sequence: Option<u32>,
    poll_running: bool,
    panel_session: String,
}

impl ClipboardRuntime {
    pub fn new(dir: PathBuf) -> Result<Self, AppError> {
        let settings = load_settings(&dir)?;
        let store = if settings.recording_enabled {
            Some(open_store(&dir)?)
        } else {
            None
        };
        let mode = if settings.recording_enabled && is_paused(&settings) {
            ClipboardMode::Paused
        } else if settings.recording_enabled {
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
                last_sequence: if mode == ClipboardMode::Running {
                    read_change_count()
                } else {
                    0
                },
                owned_sequence: None,
                poll_running: false,
                panel_session: String::new(),
            }),
            shutdown: AtomicBool::new(false),
            generation: AtomicU64::new(1),
            wake: tokio::sync::Notify::new(),
            capture: tokio::sync::Mutex::new(()),
        })
    }

    pub fn start(self: Arc<Self>, app: &AppHandle) -> Result<(), AppError> {
        let settings = self.read_settings()?;
        if !settings.recording_enabled {
            return Ok(());
        }
        let registered = shortcuts::replace(
            app,
            Target::Clipboard,
            active_shortcut(&settings),
            settings.shortcut_takeover,
            || Ok(()),
        );
        self.ensure_poll(app);
        window::prewarm_clipboard_panel(app).map_err(|e| AppError::new("clipboard_window", e))?;
        registered
    }

    pub fn status(&self) -> Result<ClipboardStatus, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let revision = state
            .store
            .as_ref()
            .map(|s| s.history_revision())
            .transpose()?
            .unwrap_or_else(|| "0".into());
        let (paste_auto_available, paste_auto_hint) = paste_dispatch_status();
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
            paste_auto_available,
            paste_auto_hint,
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
        let current = self.read_settings()?;
        if patch
            .expected_revision
            .is_some_and(|r| r != current.revision)
        {
            return Err(AppError::new("clipboard_conflict", "设置已更新，请重试"));
        }
        let mut next = current.clone();
        apply_patch(&mut next, &patch);
        next.revision = next.revision.saturating_add(1);
        if !(1..=4).contains(&next.panel_rows)
            || !(1..=8).contains(&next.card_size)
            || !(144..=640).contains(&next.card_width)
            || !(100..=400).contains(&next.card_height)
            || next.panel_height > 16384
            || next.max_entries == 0
            || next.max_bytes_mb == 0
            || next.retention_days == 0
        {
            return Err(AppError::new(
                "clipboard_settings",
                "无效的面板尺寸或存储上限",
            ));
        }
        let editing_shortcut = patch.invoke_shortcut.is_some();
        let persist = || {
            let mut state = self.inner.lock().map_err(lock_err)?;
            if current.revision != state.settings.revision {
                return Err(AppError::new("clipboard_conflict", "设置已更新，请重试"));
            }
            if next.recording_enabled && state.store.is_none() {
                state.store = Some(open_store(&state.dir)?)
            }
            let save = || save_settings(&state.dir, &next);
            if let Some(store) = state.store.as_ref().filter(|_| {
                current.max_entries != next.max_entries
                    || current.max_bytes_mb != next.max_bytes_mb
                    || current.retention_days != next.retention_days
            }) {
                store.update_limits(&next, save)?;
            } else {
                save()?
            }
            let mode = if !next.recording_enabled {
                ClipboardMode::Off
            } else if is_paused(&next) {
                ClipboardMode::Paused
            } else {
                ClipboardMode::Running
            };
            if mode != state.mode {
                self.generation.fetch_add(1, Ordering::SeqCst);
                state.poll_running = false;
                if mode == ClipboardMode::Running {
                    state.last_sequence = read_change_count();
                    state.owned_sequence = None
                }
            }
            if mode == ClipboardMode::Off {
                state.store = None
            }
            state.mode = mode;
            state.settings = next.clone();
            Ok(())
        };
        if clipboard_supported()
            && (current.recording_enabled != next.recording_enabled
                || (editing_shortcut && next.recording_enabled))
        {
            shortcuts::replace(
                app,
                Target::Clipboard,
                active_shortcut(&next),
                next.shortcut_takeover,
                persist,
            )?;
        } else {
            if editing_shortcut {
                shortcuts::check_inactive(app, &next.invoke_shortcut, next.shortcut_takeover)
                    .map_err(|e| AppError::new("clipboard_shortcut", e))?;
            }
            persist()?;
        }
        self.wake.notify_waiters();
        self.ensure_poll(app);
        if current.recording_enabled && !next.recording_enabled {
            window::release_panel(app).map_err(|e| AppError::new("clipboard_window", e))?;
        }
        #[cfg(target_os = "macos")]
        if !current.recording_enabled && next.recording_enabled {
            // Recording is already active. A failed prewarm can retry on first use.
            if let Err(e) = window::prewarm_clipboard_panel(app) {
                eprintln!("[clipboard] prewarm after enabling failed: {e}");
            }
        }
        if (current.recording_enabled != next.recording_enabled
            || current.pause_until != next.pause_until)
            && app.try_state::<crate::app::state::AppState>().is_some()
        {
            crate::app::tray::refresh_tray(app);
        }
        if current.max_entries != next.max_entries
            || current.max_bytes_mb != next.max_bytes_mb
            || current.retention_days != next.retention_days
        {
            self.maybe_emit_capture(app)
        }
        notify::preferences_changed(app, next.revision);
        Ok(next)
    }

    pub async fn history_page(
        &self,
        query: HistoryPageQuery,
        app: &AppHandle,
    ) -> Result<HistoryPage, AppError> {
        // The first page must include a copy made immediately before the shortcut.
        // Later searches and scrolls in this session only read the store.
        let opening = self.inner.lock().map_err(lock_err)?.panel_session != query.session;
        let captured = opening && self.tick_capture().await?;
        let mut state = self.inner.lock().map_err(lock_err)?;
        state.panel_session = query.session;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        let store = Arc::clone(store);
        drop(state);
        let page = store.filtered_page(
            query.search.trim(),
            &query.group,
            &query.kind_filter,
            query.limit.min(64),
            query.cursor.as_deref(),
        )?;
        if captured {
            notify::history_changed_in_settings(app, &page.revision);
        }
        Ok(page)
    }

    pub fn history_preview(&self, query: HistoryPreviewQuery) -> Result<HistoryPreview, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        store.preview_entry(&query.id, query.revision)
    }

    pub fn groups_list(&self) -> Result<Vec<ClipboardGroupView>, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        store.list_groups()
    }

    pub fn mutate(&self, req: MutateRequest, app: &AppHandle) -> Result<MutateResult, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        if let Some(expected) = req.expected_history_revision.as_deref() {
            let rev = state
                .store
                .as_ref()
                .ok_or_else(|| AppError::new("clipboard_off", "历史未启用"))?
                .history_revision()?;
            if expected != rev {
                return Err(AppError::new(
                    "clipboard_conflict",
                    "history revision conflict",
                ));
            }
        }
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "历史未启用"))?;
        let result = store.mutate_with_limit(req.body, state.settings.max_bytes_mb)?;
        if result.undo_token.is_some() {
            let store = Arc::downgrade(store);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                if let Some(store) = store.upgrade() {
                    store.expire_undo();
                }
            });
        }
        drop(state);
        notify::history_changed(app, &result.history_revision);
        Ok(result)
    }

    pub fn cleanup_preview(
        &self,
        caller: &str,
        req: CleanupPreviewRequest,
    ) -> Result<CleanupPreview, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        store.cleanup_preview(caller, req.scope, req.include_favorites)
    }

    pub fn cleanup_confirm(
        &self,
        caller: &str,
        req: CleanupConfirmRequest,
        app: &AppHandle,
    ) -> Result<MutateResult, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        let result = store.cleanup_confirm(caller, &req.token)?;
        drop(state);
        notify::history_changed(app, &result.history_revision);
        Ok(result)
    }

    fn history_revision(&self) -> Result<String, AppError> {
        let state = self.inner.lock().map_err(lock_err)?;
        let store = state
            .store
            .as_ref()
            .ok_or_else(|| AppError::new("clipboard_off", "history not available"))?;
        store.history_revision()
    }

    fn maybe_emit_capture(&self, app: &AppHandle) {
        if let Ok(rev) = self.history_revision() {
            notify::history_changed(app, &rev);
        }
    }

    pub fn perform(&self, req: PerformRequest, app: &AppHandle) -> Result<PerformResult, AppError> {
        if !paste_session::claim_write_id(&req.write_id) {
            return Ok(PerformResult {
                outcome: PerformOutcome::Unavailable,
                message: Some("重复操作已忽略".into()),
            });
        }

        let settings = self.read_settings()?;
        let target = paste_session::armed_target();
        let sequence = read_change_count();
        let written = {
            let mut state = self.inner.lock().map_err(lock_err)?;
            let store = state
                .store
                .as_ref()
                .ok_or_else(|| AppError::new("clipboard_off", "历史未启用"))?;
            if req.session.is_empty()
                || req.session != state.panel_session
                || req.draft.as_ref().is_some_and(|v| v.len() > 512 * 1024)
            {
                return Err(AppError::new(
                    "clipboard_perform",
                    "当前选择已过期或副本过大",
                ));
            }
            if req.entry_ids.is_empty()
                || req.entry_ids.len() != req.revisions.len()
                || req.entry_ids.len() > 64
            {
                return Err(AppError::new("clipboard_perform", "选择无效"));
            }
            let mut text = String::new();
            let mut image = None;
            let mut rich = None;
            for (id, rev) in req.entry_ids.iter().zip(&req.revisions) {
                let kind = store.checked_kind(id, *rev)?;
                let bytes = store.read_payload(id)?;
                if kind == EntryKind::Image {
                    if req.entry_ids.len() != 1
                        || req.draft.is_some()
                        || req.action == PerformAction::PastePlain
                    {
                        return Err(AppError::new("clipboard_perform", "图片请单独使用普通粘贴"));
                    }
                    image = Some(bytes);
                } else if kind == EntryKind::RichText
                    && req.entry_ids.len() == 1
                    && req.action != PerformAction::PastePlain
                    && req.draft.is_none()
                {
                    rich = Some(bytes);
                } else {
                    if !text.is_empty() {
                        text.push('\n')
                    }
                    text.push_str(
                        std::str::from_utf8(super::platform::plain_bytes(kind, &bytes))
                            .map_err(|e| AppError::new("clipboard_perform", e.to_string()))?,
                    );
                    if text.len() > 8 * 1024 * 1024 {
                        return Err(AppError::new("clipboard_perform", "合并内容过大"));
                    }
                }
            }
            if read_change_count() != sequence {
                return Ok(PerformResult {
                    outcome: PerformOutcome::Changed,
                    message: Some("剪贴板已变化，已取消粘贴".into()),
                });
            }
            let written = match image {
                Some(bytes) => super::platform::write_image(&bytes),
                None if rich.is_some() => {
                    let (plain, format, raw) = rich
                        .as_deref()
                        .and_then(super::platform::rich_parts)
                        .ok_or_else(|| AppError::new("clipboard_perform", "富文本无效"))?;
                    super::platform::write_rich(plain, format, raw)
                }
                None => write_text_to_clipboard(req.draft.as_deref().unwrap_or(&text)),
            }
            .map_err(|e| AppError::new("clipboard_perform", e))?;
            if settings.pin_after_use && req.entry_ids.len() == 1 {
                store.touch_used(&req.entry_ids[0])?;
            }
            state.owned_sequence = Some(written);
            state.last_sequence = written;
            written
        };
        self.maybe_emit_capture(app);

        if read_change_count() != written {
            return Ok(PerformResult {
                outcome: PerformOutcome::Changed,
                message: Some("剪贴板已变化，已取消粘贴".into()),
            });
        }
        if matches!(req.action, PerformAction::CopyOnly) {
            return Ok(PerformResult {
                outcome: PerformOutcome::Copied,
                message: None,
            });
        }

        let Some(target) = target else {
            return Ok(PerformResult {
                outcome: PerformOutcome::Copied,
                message: Some("已复制到剪贴板，请在目标应用手动粘贴".into()),
            });
        };

        window::prepare_panel_for_paste(app, settings.collapse_after_paste, settings.pinned_panel);

        if read_change_count() != written {
            return Ok(PerformResult {
                outcome: PerformOutcome::Changed,
                message: Some("剪贴板已变化，已取消粘贴".into()),
            });
        }

        match dispatch_paste_to_target(&target, written) {
            Ok(()) => Ok(PerformResult {
                outcome: PerformOutcome::Dispatched,
                message: None,
            }),
            Err(e) => Ok(PerformResult {
                outcome: PerformOutcome::Copied,
                message: Some(format!("已复制；自动粘贴失败：{e}")),
            }),
        }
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

    pub fn reset_history(self: &Arc<Self>, app: &AppHandle) -> Result<(), AppError> {
        let (store, revision) = self.reset_store()?;
        notify::history_changed(app, &revision);
        store.compact_after_reset()
    }

    fn reset_store(&self) -> Result<(Arc<ClipboardStore>, String), AppError> {
        let mut state = self.inner.lock().map_err(lock_err)?;
        // Keep the active handle until commit. Swapping it also invalidates
        // in-flight captures, pending cleanup and undo from before the reset.
        let store = open_store(&state.dir)?;
        let revision = store.clear_history()?;
        state.store = state.settings.recording_enabled.then(|| Arc::clone(&store));
        state.last_sequence = read_change_count();
        state.owned_sequence = None;
        Ok((store, revision))
    }

    pub fn stop_all(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut state) = self.inner.lock() {
            state.store = None;
            state.mode = ClipboardMode::Off;
            state.poll_running = false;
        }
    }

    pub fn ensure_poll(self: &Arc<Self>, app: &AppHandle) {
        let gen = {
            let Ok(mut state) = self.inner.lock() else {
                return;
            };
            if state.mode != ClipboardMode::Running
                || state.poll_running
                || self.shutdown.load(Ordering::SeqCst)
            {
                return;
            }
            state.poll_running = true;
            self.generation.load(Ordering::SeqCst)
        };
        let runtime = Arc::clone(self);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                if runtime.generation.load(Ordering::SeqCst) != gen
                    || runtime.shutdown.load(Ordering::SeqCst)
                {
                    break;
                }
                tokio::select! {
                    _=runtime.wake.notified()=>{},
                    _=tokio::time::sleep(std::time::Duration::from_millis(POLL_MS))=>{},
                }
                if runtime.generation.load(Ordering::SeqCst) != gen {
                    break;
                }
                match runtime.tick_capture().await {
                    Ok(true) => runtime.maybe_emit_capture(&app),
                    Ok(false) => {}
                    Err(e) => eprintln!("[clipboard] capture failed: {}", e.message),
                }
            }
        });
    }

    async fn tick_capture(&self) -> Result<bool, AppError> {
        // last_sequence is claimed before decoding. Wait for an in-flight poll
        // to commit without holding the runtime state lock or blocking the UI.
        let _capture = self.capture.lock().await;
        let (settings, current, store) = {
            let mut state = self.inner.lock().map_err(lock_err)?;
            if state.mode != ClipboardMode::Running || is_paused(&state.settings) {
                return Ok(false);
            }
            let current = read_change_count();
            if current == state.last_sequence {
                return Ok(false);
            }
            state.last_sequence = current;
            if state.owned_sequence == Some(current) {
                return Ok(false);
            }
            (
                state.settings.clone(),
                current,
                state
                    .store
                    .clone()
                    .ok_or_else(|| AppError::new("clipboard_off", "历史未启用"))?,
            )
        };
        let Some(item) = read_clipboard(settings.ignore_transient, settings.ignore_concealed)
        else {
            return Ok(false);
        };
        if item.sequence != current
            || item.skip_reason.is_some()
            || item.bytes.is_empty()
            || (item.kind == EntryKind::Image && !settings.record_images)
            || (item.kind == EntryKind::FilePaths && !settings.record_file_paths)
            || item.source_app.iter().chain(&item.source_file).any(|app| {
                settings
                    .ignored_apps
                    .iter()
                    .any(|a| app_key(a).eq_ignore_ascii_case(app_key(app)))
            })
        {
            return Ok(false);
        }
        let payload = StoredPayload {
            kind: item.kind,
            plain: item.bytes,
            source_app: item.source_app,
        };
        let prepared = store.prepare_capture(payload)?;
        let state = self.inner.lock().map_err(lock_err)?;
        if state.mode != ClipboardMode::Running
            || settings.revision != state.settings.revision
            || state.last_sequence != current
            || !state.store.as_ref().is_some_and(|s| Arc::ptr_eq(s, &store))
        {
            return Ok(false);
        }
        Ok(store.commit_capture(prepared, &settings)?.is_some())
    }
}

fn open_store(dir: &std::path::Path) -> Result<Arc<ClipboardStore>, AppError> {
    let store = ClipboardStore::open(dir)?;
    store.update_limits(&load_settings(dir)?, || Ok(()))?;
    Ok(Arc::new(store))
}

fn app_key(name: &str) -> &str {
    let name = name.trim();
    match name.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("app") || ext.eq_ignore_ascii_case("exe") => {
            stem
        }
        _ => name,
    }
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
    set!(panel_height);
    set!(card_size);
    set!(card_width);
    set!(card_height);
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
    if let Some(key) = &patch.invoke_shortcut {
        settings.invoke_shortcut = key.clone();
        settings.shortcut_takeover = !key.is_empty() && patch.shortcut_takeover.unwrap_or(false);
    }
    if let Some(pin) = patch.pinned_panel {
        settings.pinned_panel = pin;
        settings.collapse_after_paste = !pin
    } else if let Some(collapse) = patch.collapse_after_paste {
        settings.pinned_panel = !collapse
    }
    if let Some(apps) = patch.ignored_apps.clone() {
        let mut seen = std::collections::HashSet::new();
        settings.ignored_apps = apps
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && seen.insert(app_key(s).to_ascii_lowercase()))
            .map(str::to_owned)
            .collect();
    }
    if let Some(pause) = patch.pause_until.clone() {
        settings.pause_until = pause.filter(|s| !s.is_empty());
    }
}

fn lock_err<T: std::fmt::Display>(_e: T) -> AppError {
    AppError::new("clipboard_runtime", "state lock poisoned")
}

fn active_shortcut(settings: &ClipboardSettings) -> &str {
    if clipboard_supported() && settings.recording_enabled {
        &settings.invoke_shortcut
    } else {
        ""
    }
}

fn is_paused(settings: &ClipboardSettings) -> bool {
    let Some(until) = settings.pause_until.as_deref() else {
        return false;
    };
    until == "manual"
        || chrono::DateTime::parse_from_rfc3339(until)
            .map(|t| t > chrono::Utc::now())
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri_plugin_global_shortcut::Shortcut;
    use tempfile::TempDir;

    #[test]
    fn ignored_applications_merge_typed_and_picked_names() {
        let mut settings = ClipboardSettings::default();
        apply_patch(
            &mut settings,
            &ClipboardSettingsPatch {
                ignored_apps: Some(vec![
                    " Editor.app ".into(),
                    "editor".into(),
                    "Mail.exe".into(),
                    "MAIL.EXE".into(),
                    " ".into(),
                ]),
                ..Default::default()
            },
        );
        assert_eq!(settings.ignored_apps, ["Editor.app", "Mail.exe"]);
    }

    #[test]
    fn disabling_history_releases_the_shortcut_without_forgetting_it() {
        let mut settings = ClipboardSettings::default();
        let key = settings.invoke_shortcut.clone();
        settings.recording_enabled = false;
        assert_eq!(active_shortcut(&settings), "");
        settings.recording_enabled = true;
        settings.pause_until = Some("manual".into());
        assert_eq!(active_shortcut(&settings), key);
    }

    #[test]
    fn clipboard_custom_card_dimensions_survive_preset_and_restart() {
        let dir = TempDir::new().unwrap();
        let mut settings = ClipboardSettings::default();
        for patch in [
            serde_json::json!({"card_size":8,"card_width":214,"card_height":126,"panel_height":547}),
            serde_json::json!({"card_size":1}),
        ] {
            apply_patch(&mut settings, &serde_json::from_value(patch).unwrap());
        }
        save_settings(dir.path(), &settings).unwrap();
        let saved = serde_json::to_value(load_settings(dir.path()).unwrap()).unwrap();
        assert_eq!(saved["card_size"], 1);
        assert_eq!(saved["card_width"], 214);
        assert_eq!(saved["card_height"], 126);
        assert_eq!(saved["panel_height"], 547);
    }

    #[test]
    fn clipboard_takeover_is_saved_only_for_the_selected_shortcut() {
        let dir = TempDir::new().unwrap();
        let mut old = serde_json::to_value(ClipboardSettings::default()).unwrap();
        old.as_object_mut().unwrap().remove("shortcut_takeover");
        let mut settings: ClipboardSettings = serde_json::from_value(old).unwrap();
        for patch in [
            serde_json::json!({"invoke_shortcut":"Control+Alt+Space","shortcut_takeover":true}),
            serde_json::json!({"recording_enabled":false}),
            serde_json::json!({"recording_enabled":true}),
        ] {
            apply_patch(&mut settings, &serde_json::from_value(patch).unwrap());
        }
        save_settings(dir.path(), &settings).unwrap();
        let mut saved = load_settings(dir.path()).unwrap();
        assert_eq!(saved.invoke_shortcut, "Control+Alt+Space");
        assert_eq!(
            serde_json::to_value(&saved).unwrap()["shortcut_takeover"],
            true
        );
        apply_patch(
            &mut saved,
            &ClipboardSettingsPatch {
                invoke_shortcut: Some("Control+Alt+V".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            serde_json::to_value(saved).unwrap()["shortcut_takeover"],
            false
        );
    }

    #[test]
    fn default_invoke_shortcut_parses() {
        let s = crate::clipboard::types::default_invoke_shortcut();
        if !crate::clipboard::platform::clipboard_supported() {
            assert!(s.is_empty());
            return;
        }
        assert!(!s.is_empty());
        let _: Shortcut = s
            .parse()
            .expect("invoke shortcut must parse for global-hotkey");
    }

    #[test]
    fn new_history_needs_no_key_or_key_reference() {
        let dir = TempDir::new().unwrap();
        drop(open_store(dir.path()).unwrap());
        assert!(!dir.path().join("master.key").exists());
        assert!(!dir.path().join("master.ref").exists());
        std::fs::write(dir.path().join("master.ref"), "stale").unwrap();
        open_store(dir.path()).unwrap();
    }

    #[test]
    fn reset_rolls_back_on_failure_and_keeps_recording() {
        use crate::clipboard::{store::HISTORY_DB, MutateOp};
        let dir = TempDir::new().unwrap();
        let runtime = ClipboardRuntime::new(dir.path().into()).unwrap();
        let store = runtime.inner.lock().unwrap().store.clone().unwrap();
        let capture = |text: &str| {
            store
                .insert_capture(
                    StoredPayload {
                        kind: EntryKind::PlainText,
                        plain: text.as_bytes().to_vec(),
                        source_app: None,
                    },
                    true,
                    300,
                )
                .unwrap()
                .unwrap()
        };
        let mutate = |op| store.mutate_with_limit(op, 100);
        let id = capture("keep");
        mutate(MutateOp::ToggleFavorite {
            entry_ids: vec![id],
        })
        .unwrap();
        mutate(MutateOp::CreateGroup {
            name: "test".into(),
        })
        .unwrap();
        let db = rusqlite::Connection::open(dir.path().join(HISTORY_DB)).unwrap();
        db.execute_batch(
            "CREATE TRIGGER block_reset BEFORE DELETE ON groups
            BEGIN SELECT RAISE(ABORT,'cannot reset'); END;",
        )
        .unwrap();
        assert!(runtime.reset_store().is_err());
        assert_eq!(runtime.storage_stats().unwrap().favorite_count, 1);
        assert_eq!(runtime.groups_list().unwrap().len(), 1);
        let second = capture("next");
        assert_eq!(runtime.storage_stats().unwrap().entry_count, 2);
        mutate(MutateOp::DeleteEntries {
            entry_ids: vec![second],
        })
        .unwrap();
        db.execute_batch("DROP TRIGGER block_reset").unwrap();
        let before = store.history_revision().unwrap();
        let (active, revision) = runtime.reset_store().unwrap();
        assert_ne!(before, revision);
        assert_eq!(runtime.history_revision().unwrap(), revision);
        assert_eq!(runtime.storage_stats().unwrap().entry_count, 0);
        assert!(runtime.groups_list().unwrap().is_empty());
        assert!(active.mutate_with_limit(MutateOp::UndoDelete, 100).is_err());
    }

    #[test]
    fn runtime_records_by_default_on_fresh_install() {
        let dir = TempDir::new().unwrap();
        let runtime = ClipboardRuntime::new(dir.path().to_path_buf()).unwrap();
        let status = runtime.status().unwrap();
        assert_eq!(status.mode, ClipboardMode::Running);
        assert!(status.recording_enabled);
    }

    #[test]
    fn paused_history_is_readable_on_restart() {
        let dir = TempDir::new().unwrap();
        let settings = ClipboardSettings {
            pause_until: Some("manual".into()),
            ..Default::default()
        };
        save_settings(dir.path(), &settings).unwrap();
        let runtime = ClipboardRuntime::new(dir.path().into()).unwrap();
        assert_eq!(runtime.status().unwrap().mode, ClipboardMode::Paused);
        assert!(runtime.groups_list().is_ok());
        assert!(is_paused(&settings));
    }

    #[test]
    fn panel_pin_and_collapse_are_consistent() {
        let mut settings = ClipboardSettings::default();
        apply_patch(
            &mut settings,
            &ClipboardSettingsPatch {
                pinned_panel: Some(true),
                ..Default::default()
            },
        );
        assert!(!settings.collapse_after_paste);
        apply_patch(
            &mut settings,
            &ClipboardSettingsPatch {
                collapse_after_paste: Some(true),
                ..Default::default()
            },
        );
        assert!(!settings.pinned_panel);
    }
}
