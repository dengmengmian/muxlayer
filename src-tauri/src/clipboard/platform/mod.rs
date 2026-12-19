#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod stub;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub use stub::*;

use super::types::EntryKind;

#[derive(Debug, Clone)]
pub struct CapturedItem {
    pub sequence: u32,
    pub kind: EntryKind,
    pub bytes: Vec<u8>,
    pub source_app: Option<String>,
    pub skip_reason: Option<String>,
}

pub fn classify_text(text: &str) -> EntryKind {
    let trimmed = text.trim();
    if trimmed.starts_with('#')
        && trimmed.len() >= 4
        && trimmed[1..].chars().all(|c| c.is_ascii_hexdigit())
    {
        return EntryKind::HexColor;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return EntryKind::Url;
    }
    if text.contains('\n')
        && text
            .lines()
            .any(|l| l.starts_with("import ") || l.starts_with("fn ") || l.contains("=>"))
    {
        return EntryKind::Code;
    }
    if text.contains('\n')
        && text
            .lines()
            .all(|l| !l.is_empty() && std::path::Path::new(l).is_absolute())
    {
        return EntryKind::FilePaths;
    }
    EntryKind::PlainText
}
