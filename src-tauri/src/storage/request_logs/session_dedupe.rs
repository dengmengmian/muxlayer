//! 网关记过的请求,客户端自己的会话日志里还会再记一遍。这里认出是同一次,只留网关那条。
//!
//! 依据是 Token 数完全一致,且日志时间落在那次请求进行的时间段内。会话编号补到网关
//! 那条上,按会话看用量不会少。认出过的单独记下:日志文件还在,清空记录后再同步时
//! 不能又把它当成直连官方的用量。

use rusqlite::{Connection, OptionalExtension};

use super::SessionLogRow;
use crate::errors::AppError;

/// 两边各自取当前时间,允许的误差。
const CLOCK_SLACK_SECONDS: i64 = 5;
/// 客户端在回复开始时记时间,网关在结束时记。一次请求最长按一小时找。
const LONGEST_REQUEST_SECONDS: i64 = 3600;

/// Anthropic 的 input 不含缓存,其它协议含。和网关那条对比前先统一。
fn total_input(row: &SessionLogRow) -> i64 {
    let input = row.input_tokens.unwrap_or(0);
    if row.source == "claude_session" {
        input + row.cache_read_tokens.unwrap_or(0) + row.cache_write_tokens.unwrap_or(0)
    } else {
        input
    }
}

fn gateway_twin(conn: &Connection, row: &SessionLogRow) -> Result<Option<String>, AppError> {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(&row.timestamp) else {
        return Ok(None);
    };
    let at = at.with_timezone(&chrono::Utc);
    let slack = chrono::Duration::seconds(CLOCK_SLACK_SECONDS);
    Ok(conn
        .prepare_cached(
            "SELECT id FROM request_logs
             WHERE source = 'gateway' AND timestamp >= ?1 AND timestamp <= ?2
               AND status_code >= 200 AND status_code < 300
               AND (session_id IS NULL OR session_id = ?3)
               AND output_tokens = ?4
               AND (input_tokens IN (?5, ?6)
                    OR input_tokens + COALESCE(cache_read_tokens, 0)
                       + COALESCE(cache_write_tokens, 0) = ?6)
               AND julianday(timestamp) - COALESCE(latency_ms, 0) / 86400000.0
                   <= julianday(?7)
             ORDER BY timestamp LIMIT 1",
        )?
        .query_row(
            rusqlite::params![
                (at - slack).to_rfc3339(),
                (at + chrono::Duration::seconds(LONGEST_REQUEST_SECONDS)).to_rfc3339(),
                row.session_id,
                row.output_tokens,
                row.input_tokens,
                total_input(row),
                (at + slack).to_rfc3339(),
            ],
            |r| r.get(0),
        )
        .optional()?)
}

/// 是网关记过的就归到那条上并返回 true,调用方不用再写一行。
pub(super) fn attach_to_gateway(conn: &Connection, row: &SessionLogRow) -> Result<bool, AppError> {
    let Some(id) = gateway_twin(conn, row)? else {
        return Ok(false);
    };
    conn.execute(
        "UPDATE request_logs SET session_id = ?1 WHERE id = ?2",
        [&row.session_id, &id],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO session_log_matches (source, external_id) VALUES (?1, ?2)",
        [&row.source, &row.external_id],
    )?;
    Ok(true)
}

/// 处理已经重复记下的:旧版本留下的,以及会话日志先到、网关那条后到的。
pub fn merge_gateway_duplicates(conn: &Connection) -> Result<usize, AppError> {
    let first_gateway: Option<String> = conn.query_row(
        "SELECT MIN(timestamp) FROM request_logs WHERE source = 'gateway'",
        [],
        |r| r.get(0),
    )?;
    let Some(first_gateway) = first_gateway else {
        return Ok(0);
    };
    let since = (chrono::DateTime::parse_from_rfc3339(&first_gateway)
        .map_err(|e| AppError::internal(format!("bad log timestamp: {e}")))?
        - chrono::Duration::seconds(LONGEST_REQUEST_SECONDS))
    .with_timezone(&chrono::Utc)
    .to_rfc3339();
    let candidates: Vec<(String, SessionLogRow)> = conn
        .prepare(
            "SELECT id, timestamp, source, session_id, external_id, input_tokens,
                    output_tokens, cache_write_tokens, cache_read_tokens
             FROM request_logs
             WHERE source IN ('claude_session', 'codex_session', 'gemini_session')
               AND timestamp >= ?1 AND session_id IS NOT NULL AND external_id IS NOT NULL",
        )?
        .query_map([&since], |r| {
            Ok((
                r.get(0)?,
                SessionLogRow {
                    timestamp: r.get(1)?,
                    source: r.get(2)?,
                    session_id: r.get(3)?,
                    external_id: r.get(4)?,
                    input_tokens: r.get(5)?,
                    output_tokens: r.get(6)?,
                    cache_write_tokens: r.get(7)?,
                    cache_read_tokens: r.get(8)?,
                    client: String::new(),
                    provider: String::new(),
                    model: String::new(),
                    route: String::new(),
                    cost: None,
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut merged = 0;
    for chunk in candidates.chunks(super::SESSION_LOG_BATCH_SIZE) {
        let tx = crate::storage::db::begin_write(conn)?;
        for (id, row) in chunk {
            if attach_to_gateway(&tx, row)? {
                merged += tx.execute("DELETE FROM request_logs WHERE id = ?1", [id])?;
            }
        }
        tx.commit()?;
    }
    if merged > 0 {
        super::invalidate_cost_caches();
    }
    Ok(merged)
}
