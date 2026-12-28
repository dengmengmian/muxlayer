use super::{probe_shortcut, AppHandle, ShortcutConflict, ShortcutEvidence};
#[cfg(any(target_os = "macos", windows))]
#[path = "snipaste.rs"]
mod snipaste;

pub(super) fn unknown() -> ShortcutConflict {
    ShortcutConflict {
        owner: None,
        evidence: ShortcutEvidence::Unknown,
    }
}

// Keep the OS registration probe on the UI thread. Looking up configuration
// only annotates the conflict and never changes another application's settings.
pub async fn shortcut(
    app: &AppHandle,
    window: String,
    combination: &str,
) -> Result<Option<ShortcutConflict>, String> {
    let key = super::parse_shortcut(combination)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        // The saved value alone doesn't tell us whether startup registration succeeded.
        let conflict = if super::active_target(key).is_some_and(|t| t.settings_window() == window) {
            Ok(None)
        } else {
            probe_shortcut(&handle, key)
        };
        let _ = tx.send(conflict);
    })
    .map_err(|e| e.to_string())?;
    let conflict = rx.await.map_err(|e| e.to_string())??;
    #[cfg(any(target_os = "macos", windows))]
    if conflict
        .as_ref()
        .is_some_and(|c| c.evidence == ShortcutEvidence::Unknown)
    {
        let mut names = super::platform::configured_owners(key);
        if snipaste::matches(key).await? {
            names.push("Snipaste".into());
        }
        if !names.is_empty() {
            return Ok(Some(ShortcutConflict {
                owner: Some(names.join("、")),
                evidence: ShortcutEvidence::Configured,
            }));
        }
    }
    Ok(conflict)
}
