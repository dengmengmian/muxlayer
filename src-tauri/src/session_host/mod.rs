//! Session Host。
//!
//! 发现 CodeLeveler、Claude Code、Codex 已经落盘的历史，把稳定身份写进
//! MuxLayer 自己的索引。正文仍留在原生文件里。Claude Code 和 Codex 只读。
//! CodeLeveler 的控制走原生 Runtime，不在这里重做 Agent Loop。

mod claude;
mod codeleveler;
mod codex;
mod identity;
mod jsonl;
pub(crate) mod leveler_client;
pub(crate) mod leveler_control;
pub(crate) mod leveler_discover;
pub(crate) mod leveler_projection;
pub(crate) mod leveler_wire;
mod meta;
mod model;
mod parse;
mod periodic;
mod query;
mod registry;
mod scan;

pub use leveler_control::{
    shared as leveler_shared, ControlError, ControlOutcome, LiveSessionView, SessionRef,
    ShutdownReport,
};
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
