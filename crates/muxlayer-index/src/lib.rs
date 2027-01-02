//! Persistent file index, incremental refresh and change watchers for the
//! MuxLayer Cleanup Center (R9 Batch A).
//!
//! The index is a rebuildable cache: real filesystem state is always the
//! authority, and every mutating cleanup operation must re-verify live
//! metadata. It stores only metadata (names, identities, sizes, timestamps,
//! flags) — never file contents, credentials or environment values.

pub mod db;
pub mod derive;
pub mod fingerprints;
pub mod incremental;
pub mod inventory_source;
pub mod names;
pub mod preview;
pub mod query;
pub mod schema;
pub mod sync;
pub mod watcher;
pub mod writer;

use std::fmt;

#[derive(Debug)]
pub enum IndexError {
    Sql(rusqlite::Error),
    Io(std::io::Error),
    Invalid(String),
    Busy(String),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::Sql(e) => write!(f, "索引数据库错误：{e}"),
            IndexError::Io(e) => write!(f, "索引文件系统错误：{e}"),
            IndexError::Invalid(msg) => write!(f, "索引数据无效：{msg}"),
            IndexError::Busy(msg) => write!(f, "索引写入冲突：{msg}"),
        }
    }
}

impl std::error::Error for IndexError {}

impl From<rusqlite::Error> for IndexError {
    fn from(e: rusqlite::Error) -> Self {
        IndexError::Sql(e)
    }
}

impl From<std::io::Error> for IndexError {
    fn from(e: std::io::Error) -> Self {
        IndexError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, IndexError>;
