//! Client-local session log synchronisation.
//!
//! For users who sometimes go through AgentGate and sometimes use the
//! official CLI directly, the gateway can only see half their traffic.
//! This module bridges the gap by scanning the local session log files
//! that Claude Code / Codex / Gemini CLI write to disk, extracting per-message
//! token usage, and writing the rows into `request_logs` with
//! `source = '<client>_session'`.
//!
//! Every parsed row carries:
//!   - `external_id`: a stable identifier from the file (message id / event
//!     index). The sync layer SELECTs `external_id` already in the DB and
//!     skips them, so re-running the sync is idempotent.
//!   - `session_id`: the file's session uuid. Aggregates by-session view.
//!   - `timestamp`: the actual event time from the file, not `now()`.
//!
//! Parsers are best-effort: malformed lines are skipped silently, file IO
//! errors return an error in the SyncResult but don't crash; missing client
//! directories yield an empty result (the user might not have installed it).

pub mod claude;
pub mod codex;
pub mod gemini;
pub mod periodic;

use serde::{Deserialize, Serialize};

/// One sync run's outcome — same shape across all clients. Aggregated for
/// the GUI's "synced X conversations, Y new messages" status.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct SyncResult {
    pub files_scanned: u32,
    pub imported: u32,
    pub skipped: u32,
    pub errors: Vec<String>,
}

impl SyncResult {
    pub fn merge(&mut self, other: SyncResult) {
        self.files_scanned += other.files_scanned;
        self.imported += other.imported;
        self.skipped += other.skipped;
        self.errors.extend(other.errors);
    }
}

/// 超过日志保留期的不导入:导进来一小时内就会被清理掉,下次同步又导一遍。
fn drop_expired<T>(
    conn: &rusqlite::Connection,
    rows: Vec<T>,
    timestamp: impl Fn(&T) -> &str,
) -> Result<Vec<T>, crate::errors::AppError> {
    let days = crate::storage::gateway_settings::get(conn)?.log_retention_days;
    let cutoff = chrono::Utc::now() - chrono::Duration::days(days);
    Ok(rows
        .into_iter()
        .filter(|row| {
            chrono::DateTime::parse_from_rfc3339(timestamp(row)).map_or(true, |at| at >= cutoff)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rows_past_the_retention_period_are_not_imported() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        let days = crate::storage::gateway_settings::get(&conn)
            .unwrap()
            .log_retention_days;
        let ago = |d: i64| (chrono::Utc::now() - chrono::Duration::days(d)).to_rfc3339();
        let rows = vec![ago(days + 1), ago(days - 1), "not a time".to_string()];
        let kept = super::drop_expired(&conn, rows.clone(), |r| r).unwrap();
        assert_eq!(kept, rows[1..]);
    }
}
