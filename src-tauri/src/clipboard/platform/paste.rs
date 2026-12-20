#[derive(Debug, Clone)]
pub struct PasteTarget {
    #[cfg(target_os = "macos")]
    pub pid: i32,
    pub label: String,
    #[cfg(target_os = "windows")]
    pub hwnd: isize,
}
