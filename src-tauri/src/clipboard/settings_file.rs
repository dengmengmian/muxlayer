use std::fs;
use std::path::Path;

use super::types::ClipboardSettings;
use crate::errors::AppError;

pub fn settings_path(dir: &Path) -> std::path::PathBuf {
    dir.join("settings.json")
}

pub fn load_settings(dir: &Path) -> Result<ClipboardSettings, AppError> {
    let path = settings_path(dir);
    if !path.exists() {
        return Ok(ClipboardSettings::default());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| AppError::new("clipboard_settings", format!("read: {e}")))?;
    serde_json::from_str(&raw)
        .map_err(|e| AppError::new("clipboard_settings", format!("parse: {e}")))
}

pub fn save_settings(dir: &Path, settings: &ClipboardSettings) -> Result<(), AppError> {
    fs::create_dir_all(dir)
        .map_err(|e| AppError::new("clipboard_settings", format!("mkdir: {e}")))?;
    let path = settings_path(dir);
    let tmp = dir.join("settings.json.tmp");
    let raw = serde_json::to_string_pretty(settings)
        .map_err(|e| AppError::new("clipboard_settings", format!("serialize: {e}")))?;
    fs::write(&tmp, &raw)
        .map_err(|e| AppError::new("clipboard_settings", format!("write tmp: {e}")))?;
    fs::rename(&tmp, &path)
        .map_err(|e| AppError::new("clipboard_settings", format!("rename: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn roundtrip_settings_json() {
        let dir = TempDir::new().unwrap();
        let settings = ClipboardSettings {
            recording_enabled: true,
            revision: 2,
            ..Default::default()
        };
        save_settings(dir.path(), &settings).unwrap();
        let loaded = load_settings(dir.path()).unwrap();
        assert_eq!(loaded.revision, 2);
        assert!(loaded.recording_enabled);
    }
}
