//! 只读 Session Host。
//!
//! 发现 CodeLeveler、Claude Code、Codex 已经落盘的历史，把稳定身份写进
//! MuxLayer 自己的索引。正文仍留在原生文件里，分页时再按偏移去读。
//! 这里不启动 Agent，也不提供恢复、提交、steer 或审批。

mod claude;
mod codeleveler;
mod codex;
mod identity;
mod jsonl;
mod meta;
mod model;
mod parse;
mod periodic;
mod query;
mod registry;
mod scan;

pub use model::{
    AgentScanNote, HistoryMessage, ScanReport, SessionCapabilities, SessionIdentity,
    SessionListItem, SessionListPage, SessionListQuery, SessionReadPage, SessionReadQuery,
    SourceError,
};
pub use periodic::spawn;
pub use query::{list_page, projects, read_page, scan_status};
pub use scan::{scan, scan_with_roots, ScanRoots};

#[cfg(test)]
mod tests;
