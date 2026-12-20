//! 独立剪贴板历史模块：采集、存储、窗口与 IPC。

pub mod types;

#[cfg(feature = "clipboard-history")]
pub mod images;
#[cfg(feature = "clipboard-history")]
pub mod layout;
#[cfg(feature = "clipboard-history")]
pub mod notify;
#[cfg(feature = "clipboard-history")]
pub mod paste_session;
#[cfg(feature = "clipboard-history")]
pub mod platform;
#[cfg(feature = "clipboard-history")]
pub mod runtime;
#[cfg(feature = "clipboard-history")]
pub mod settings_file;
#[cfg(feature = "clipboard-history")]
pub mod store;
#[cfg(feature = "clipboard-history")]
pub mod window;

#[cfg(feature = "clipboard-history")]
pub use runtime::ClipboardRuntime;

pub use types::*;
