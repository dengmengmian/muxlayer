//! 逻辑请求视图:同一个 request_id 的多次上游尝试合并成一条。
//!
//! 唯一事实来源仍是 request_logs(每次尝试一行)。「最后一次尝试」决定请求的最终结果,
//! 之前的尝试只是过程。旧数据没有 attempt_index,按写入顺序取最后一行。

use rusqlite::types::ToSql;
use rusqlite::{Connection, OptionalExtension, Row};

use crate::errors::AppError;
use crate::gateway::auto_compact::INTERNAL_COMPACT_ROUTE;
use crate::models::request_log::{
    FailureKind, InternalCall, ProviderFailure, ProviderLastResults, RequestAttempt,
    RequestOutcome, RequestPage, RequestQuery, RequestSummary, RequestTrace,
};

/// 同一请求还有更晚的尝试时,这一行只是过程,不是最终结果。
pub(super) const SUPERSEDED_SQL: &str = "EXISTS (
    SELECT 1 FROM request_logs n
    WHERE n.request_id = r.request_id AND n.source = 'gateway' AND n.rowid != r.rowid
      AND (COALESCE(n.attempt_index, 0) > COALESCE(r.attempt_index, 0)
           OR (COALESCE(n.attempt_index, 0) = COALESCE(r.attempt_index, 0) AND n.rowid > r.rowid)))";

/// 失败归类的唯一定义,只看状态码和错误码,不匹配错误文案。
const FAILURE_KIND_SQL: &str = "CASE
    WHEN r.status_code >= 200 AND r.status_code < 300 THEN NULL
    WHEN r.status_code IS NULL THEN NULL
    WHEN r.error_code = 'DAILY_BUDGET_EXCEEDED' THEN 'budget'
    WHEN r.status_code = 499 THEN 'cancelled'
    WHEN r.error_code IN ('ACTIVE_PROVIDER_NOT_FOUND', 'ROUTE_PROFILE_EMPTY', 'NO_PROVIDER_CANDIDATE') THEN 'no_route'
    WHEN r.error_code = 'PROVIDER_API_KEY_MISSING' THEN 'missing_credential'
    WHEN r.error_code IN ('PROVIDER_REQUEST_FAILED', 'PASS_THROUGH_REQUEST_FAILED', 'PASS_THROUGH_STREAM_FAILED') THEN 'network'
    WHEN r.status_code IN (401, 403) THEN 'auth'
    WHEN r.status_code = 429 THEN 'rate_limited'
    WHEN r.status_code = 402 THEN 'quota'
    WHEN r.status_code IN (408, 504) THEN 'timeout'
    WHEN r.status_code >= 500 THEN 'server'
    WHEN r.status_code >= 400 THEN 'invalid_request'
    ELSE 'other' END";

const ATTEMPTS_SQL: &str = "(SELECT COUNT(*) FROM request_logs a
    WHERE a.request_id = r.request_id AND a.source = 'gateway')";

fn kind_from_sql(raw: Option<String>) -> Option<FailureKind> {
    raw.and_then(|s| serde_json::from_value(serde_json::Value::String(s)).ok())
}

fn kind_to_sql(kind: FailureKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn outcome_of(
    source: &str,
    status: Option<i64>,
    attempts: i64,
    kind: Option<FailureKind>,
) -> RequestOutcome {
    if source != "gateway" {
        return RequestOutcome::Imported;
    }
    match (status, kind) {
        (Some(200..=299), _) if attempts > 1 => RequestOutcome::SucceededAfterSwitch,
        (Some(200..=299), _) => RequestOutcome::Succeeded,
        (_, Some(FailureKind::Cancelled)) => RequestOutcome::Cancelled,
        (_, Some(FailureKind::Budget)) => RequestOutcome::Blocked,
        (None, _) => RequestOutcome::Unknown,
        _ => RequestOutcome::Failed,
    }
}

fn where_clause(query: &RequestQuery) -> (String, Vec<Box<dyn ToSql>>) {
    let mut sql = format!(
        " WHERE (r.route IS NULL OR r.route != '{INTERNAL_COMPACT_ROUTE}')
          AND (r.source IS NOT 'gateway' OR NOT {SUPERSEDED_SQL})"
    );
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();
    let mut eq = |sql: &mut String, clause: &str, value: &Option<String>| {
        if let Some(v) = value {
            params.push(Box::new(v.clone()));
            sql.push_str(" AND ");
            sql.push_str(&clause.replace('?', &format!("?{}", params.len())));
        }
    };
    eq(&mut sql, "r.timestamp >= ?", &query.from);
    eq(&mut sql, "r.timestamp < ?", &query.to);
    eq(&mut sql, "r.client = ?", &query.client);
    eq(&mut sql, "r.model = ?", &query.model);
    eq(&mut sql, "r.route = ?", &query.route);
    eq(&mut sql, "r.route_profile_id = ?", &query.route_profile_id);
    eq(&mut sql, "r.session_id = ?", &query.session_id);
    // 按供应商找请求时,只要有一次尝试用过它就算:否则切走之后就搜不到失败的那家。
    eq(
        &mut sql,
        "EXISTS (SELECT 1 FROM request_logs p WHERE p.request_id = r.request_id AND p.provider = ?)",
        &query.provider,
    );
    let source = query.source.clone();
    if source.as_deref() == Some("imported") {
        sql.push_str(" AND r.source != 'gateway'");
    } else {
        eq(&mut sql, "r.source = ?", &source);
    }
    eq(
        &mut sql,
        &format!("({FAILURE_KIND_SQL}) = ?"),
        &query.failure_kind.map(kind_to_sql),
    );
    if let Some(keyword) = query.keyword.as_deref().filter(|k| !k.trim().is_empty()) {
        let like = Some(format!("%{}%", super::query::escape_like(keyword.trim())));
        eq(
            &mut sql,
            "(r.request_id LIKE ? ESCAPE '\\' OR r.error_message LIKE ? ESCAPE '\\'
              OR r.model LIKE ? ESCAPE '\\' OR r.provider LIKE ? ESCAPE '\\')",
            &like,
        );
    }
    if let Some(outcome) = query.outcome {
        let ok = "r.status_code >= 200 AND r.status_code < 300";
        sql.push_str(&match outcome {
            RequestOutcome::Succeeded => {
                format!(" AND r.source = 'gateway' AND {ok} AND {ATTEMPTS_SQL} = 1")
            }
            RequestOutcome::SucceededAfterSwitch => {
                format!(" AND r.source = 'gateway' AND {ok} AND {ATTEMPTS_SQL} > 1")
            }
            RequestOutcome::Cancelled => " AND r.status_code = 499".to_string(),
            RequestOutcome::Blocked => " AND r.error_code = 'DAILY_BUDGET_EXCEEDED'".to_string(),
            RequestOutcome::Failed => format!(
                " AND r.source = 'gateway' AND r.status_code IS NOT NULL AND NOT ({ok})
                  AND r.status_code != 499 AND r.error_code IS NOT 'DAILY_BUDGET_EXCEEDED'"
            ),
            RequestOutcome::Imported => " AND r.source != 'gateway'".to_string(),
            RequestOutcome::Unknown => {
                " AND r.source = 'gateway' AND r.status_code IS NULL".to_string()
            }
        });
    }
    (sql, params)
}

fn summary_columns() -> String {
    format!(
        "r.id, r.request_id, r.timestamp, r.client, r.route, r.route_profile_id, r.provider,
         r.provider_id, r.model, r.status_code, r.latency_ms, r.error_code, r.error_message,
         COALESCE(r.source, 'gateway'), r.session_id, {ATTEMPTS_SQL}, {FAILURE_KIND_SQL},
         (SELECT SUM(input_tokens) FROM request_logs t WHERE t.request_id = r.request_id),
         (SELECT SUM(output_tokens) FROM request_logs t WHERE t.request_id = r.request_id),
         (SELECT SUM(cache_read_tokens) FROM request_logs t WHERE t.request_id = r.request_id),
         (SELECT SUM(cache_write_tokens) FROM request_logs t WHERE t.request_id = r.request_id),
         (SELECT SUM(cost) FROM request_logs t
            WHERE t.request_id = r.request_id OR t.parent_request_id = r.request_id),
         (SELECT GROUP_CONCAT(provider, char(31)) FROM
            (SELECT provider FROM request_logs f
              WHERE f.request_id = r.request_id AND f.rowid != r.rowid AND f.source = 'gateway'
              ORDER BY f.attempt_index, f.rowid))"
    )
}

/// `log_request_error` 在不知道供应商或模型时写的占位词。
const UNKNOWN: &str = "unknown";

fn map_summary(row: &Row) -> rusqlite::Result<RequestSummary> {
    let source: String = row.get(13)?;
    let status_code: Option<i64> = row.get(9)?;
    let attempts: i64 = row.get::<_, i64>(15)?.max(1);
    let failure_kind = kind_from_sql(row.get(16)?);
    let imported = source != "gateway";
    // 没发给任何供应商的请求(如被预算拦下)库里写的是占位词,不能当成名字展示。
    let provider_id: Option<String> = row.get(7)?;
    let known = |name: Option<String>| name.filter(|n| provider_id.is_some() || n != UNKNOWN);
    Ok(RequestSummary {
        log_id: row.get(0)?,
        request_id: row.get(1)?,
        timestamp: row.get(2)?,
        client: row.get(3)?,
        route: row.get(4)?,
        route_profile_id: row.get(5)?,
        provider: known(row.get(6)?),
        model: known(row.get(8)?),
        provider_id: provider_id.clone(),
        // 导入的记录没有真实状态和延迟,库里的 200 / 0 是占位值,不能展示成事实。
        status_code: status_code.filter(|_| !imported),
        latency_ms: row.get::<_, Option<i64>>(10)?.filter(|_| !imported),
        error_code: row.get(11)?,
        error_message: row.get(12)?,
        outcome: outcome_of(&source, status_code, attempts, failure_kind),
        failure_kind,
        source,
        session_id: row.get(14)?,
        attempts,
        input_tokens: row.get(17)?,
        output_tokens: row.get(18)?,
        cache_read_tokens: row.get(19)?,
        cache_write_tokens: row.get(20)?,
        cost: row.get(21)?,
        abandoned_providers: row
            .get::<_, Option<String>>(22)?
            .map(|s| s.split('\u{1f}').map(str::to_string).collect())
            .unwrap_or_default(),
    })
}

pub fn list_requests(conn: &Connection, query: &RequestQuery) -> Result<RequestPage, AppError> {
    let (clause, params) = where_clause(query);
    let refs: Vec<&dyn ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM request_logs r{clause}"),
        refs.as_slice(),
        |r| r.get(0),
    )?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let offset = query.offset.unwrap_or(0).max(0);
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM request_logs r{clause} ORDER BY r.timestamp DESC, r.rowid DESC
         LIMIT {limit} OFFSET {offset}",
        summary_columns()
    ))?;
    let items = stmt
        .query_map(refs.as_slice(), map_summary)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RequestPage { items, total })
}

pub fn get_request_trace(conn: &Connection, request_id: &str) -> Result<RequestTrace, AppError> {
    let summary = conn
        .query_row(
            &format!(
                "SELECT {} FROM request_logs r
                 WHERE r.request_id = ?1 AND (r.source IS NOT 'gateway' OR NOT {SUPERSEDED_SQL})
                 ORDER BY r.rowid DESC LIMIT 1",
                summary_columns()
            ),
            [request_id],
            map_summary,
        )
        .optional()?
        .ok_or_else(|| AppError::not_found("Request", request_id))?;

    let mut stmt = conn.prepare(&format!(
        "SELECT r.id, r.attempt_index, r.provider, r.provider_id, r.model, r.status_code,
                COALESCE(r.attempt_latency_ms, r.latency_ms), r.error_code, r.error_message,
                r.timestamp, {FAILURE_KIND_SQL}, r.input_tokens, r.output_tokens,
                r.cache_read_tokens, r.cache_write_tokens, r.cost, r.cost_basis
         FROM request_logs r WHERE r.request_id = ?1
         ORDER BY COALESCE(r.attempt_index, 0), r.rowid"
    ))?;
    let attempts = stmt
        .query_map([request_id], |row| {
            Ok(RequestAttempt {
                log_id: row.get(0)?,
                index: row.get(1)?,
                provider: row.get(2)?,
                provider_id: row.get(3)?,
                model: row.get(4)?,
                status_code: row.get(5)?,
                latency_ms: row.get(6)?,
                error_code: row.get(7)?,
                error_message: row.get(8)?,
                finished_at: row.get(9)?,
                failure_kind: kind_from_sql(row.get(10)?),
                input_tokens: row.get(11)?,
                output_tokens: row.get(12)?,
                cache_read_tokens: row.get(13)?,
                cache_write_tokens: row.get(14)?,
                cost: row.get(15)?,
                cost_basis: row.get(16)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT id, provider, model, status_code, latency_ms, input_tokens, output_tokens, cost,
                error_message
         FROM request_logs WHERE parent_request_id = ?1 ORDER BY rowid",
    )?;
    let internal_calls = stmt
        .query_map([request_id], |row| {
            Ok(InternalCall {
                log_id: row.get(0)?,
                provider: row.get(1)?,
                model: row.get(2)?,
                status_code: row.get(3)?,
                latency_ms: row.get(4)?,
                input_tokens: row.get(5)?,
                output_tokens: row.get(6)?,
                cost: row.get(7)?,
                error_message: row.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(RequestTrace {
        summary,
        attempts,
        internal_calls,
    })
}

/// 查「最近一条」时最多回看多少行候选,避免异常数据下扫全表。
const LATEST_LOOKBACK: i64 = 500;

/// 某条线路最近一条满足 `condition` 的请求。`condition` 只用列名,不带表前缀。
pub fn latest_for_profile(
    conn: &Connection,
    profile_id: &str,
    condition: &str,
) -> Result<Option<RequestSummary>, AppError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {} FROM request_logs r
                 WHERE r.rowid IN (
                    SELECT rowid FROM request_logs
                    WHERE route_profile_id = ?1 AND route_profile_id != '' AND {condition}
                    ORDER BY timestamp DESC LIMIT {LATEST_LOOKBACK})
                   AND r.source = 'gateway' AND NOT {SUPERSEDED_SQL}
                 ORDER BY r.timestamp DESC, r.rowid DESC LIMIT 1",
                summary_columns()
            ),
            [profile_id],
            map_summary,
        )
        .optional()?)
}

/// 某供应商最近一次真实结果:最近成功时间、最近失败(归类 + 时间 + 状态码)。
/// 优先按供应商 id 查(改名后仍准确);旧日志没有 id,退回按名称查。
pub fn provider_last_results(
    conn: &Connection,
    provider_id: &str,
    provider_name: &str,
) -> Result<ProviderLastResults, AppError> {
    let by_id = "r.provider_id IS NOT NULL AND r.provider_id = ?1";
    let by_name = "r.provider_id IS NULL AND r.provider = ?1";
    let success = |who: &str, key: &str| {
        conn.query_row(
            &format!(
                "SELECT r.timestamp FROM request_logs r WHERE {who} AND r.source = 'gateway'
                   AND r.status_code >= 200 AND r.status_code < 300
                 ORDER BY r.timestamp DESC LIMIT 1"
            ),
            [key],
            |r| r.get::<_, String>(0),
        )
        .optional()
    };
    let failure = |who: &str, key: &str| {
        conn.query_row(
            &format!(
                "SELECT r.timestamp, {FAILURE_KIND_SQL}, r.status_code, r.request_id
                 FROM request_logs r WHERE {who} AND r.source = 'gateway'
                   AND r.status_code >= 400 AND r.status_code != 499
                 ORDER BY r.timestamp DESC LIMIT 1"
            ),
            [key],
            |r| {
                Ok(ProviderFailure {
                    at: r.get(0)?,
                    kind: kind_from_sql(r.get(1)?).unwrap_or(FailureKind::Other),
                    status_code: r.get(2)?,
                    request_id: r.get(3)?,
                })
            },
        )
        .optional()
    };
    Ok(ProviderLastResults {
        last_success_at: match success(by_id, provider_id)? {
            Some(at) => Some(at),
            None => success(by_name, provider_name)?,
        },
        last_failure: match failure(by_id, provider_id)? {
            Some(f) => Some(f),
            None => failure(by_name, provider_name)?,
        },
    })
}
