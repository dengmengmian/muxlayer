mod paste;

pub use paste::PasteTarget;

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
    pub source_file: Option<String>,
    pub skip_reason: Option<String>,
}

pub fn classify_text(text: &str) -> EntryKind {
    let trimmed = text.trim();
    if trimmed.starts_with('#')
        && matches!(trimmed.len(), 4 | 7)
        && trimmed[1..].chars().all(|c| c.is_ascii_hexdigit())
    {
        return EntryKind::HexColor;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return EntryKind::Url;
    }
    if text.contains('\n')
        && text.lines().map(str::trim_start).any(|l| {
            ["import ", "fn ", "function ", "const ", "git "]
                .iter()
                .any(|prefix| l.starts_with(prefix))
                || l.contains("=>")
        })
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

// Only plain text leaves the native process. Keep the original representation for paste.
pub fn rich_payload(text: &str, format: u8, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(5 + text.len() + data.len());
    bytes.push(format);
    bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
    bytes.extend_from_slice(data);
    bytes
}

pub fn rich_parts(bytes: &[u8]) -> Option<(&str, u8, &[u8])> {
    let len = u32::from_le_bytes(bytes.get(1..5)?.try_into().ok()?) as usize;
    let text = std::str::from_utf8(bytes.get(5..5 + len)?).ok()?;
    Some((text, bytes[0], &bytes[5 + len..]))
}

pub fn plain_bytes(kind: EntryKind, bytes: &[u8]) -> &[u8] {
    if kind == EntryKind::RichText {
        if let Some((text, _, _)) = rich_parts(bytes) {
            return text.as_bytes();
        }
    }
    bytes
}

#[cfg(test)]
mod card_tests {
    use super::*;

    #[test]
    fn recognizes_code_examples_and_preserves_non_color_text() {
        assert_eq!(
            classify_text("function sum(a, b) {\n  return a + b;\n}"),
            EntryKind::Code
        );
        assert_eq!(
            classify_text("git switch main\ngit pull --ff-only"),
            EntryKind::Code
        );
        assert_eq!(classify_text("#12345"), EntryKind::PlainText);
    }
}
