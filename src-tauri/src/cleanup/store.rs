//! SQLite persistence for Cleanup Center (settings, protection rules,
//! operation history). Reuses the existing `agentgate.db` pool and additive
//! tables created in `storage::migrations`. Only metadata is stored — never
//! file contents, secrets, `.env` data or agent sessions.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::errors::AppError;

use muxlayer_cleanup::fs_safety::normalize_absolute;
use muxlayer_cleanup::protection::lexical_normalize;
use muxlayer_cleanup::types::{
    ExecReport, ItemOutcome, OutcomeStatus, Plan, PlanState, ProtectionRule,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSettings {
    pub dev_roots: Vec<String>,
    pub keep_days: u32,
    pub scan_concurrency: u32,
    pub plan_ttl_minutes: u32,
    /// R5-B: large file scan threshold (MiB, 1–102400).
    pub large_file_threshold_mb: u32,
    /// R5-C: duplicate file minimum size (MiB, 0–102400; 0 still excludes empty files).
    pub duplicate_min_size_mb: u32,
    /// R3–R6: 0 = quarantine is never auto-purged (default; no silent deletion).
    pub quarantine_auto_purge_days: u32,
    /// R3: extra application directories chosen by the user.
    pub app_extra_dirs: Vec<String>,
    /// R4: smart cleanup category toggles (JSON).
    pub smart_scope_json: String,
    /// R7: unified ScanScope selection (JSON; empty = default entire Mac).
    pub scan_scope_json: String,
}

impl Default for CleanupSettings {
    fn default() -> Self {
        Self {
            dev_roots: Vec::new(),
            keep_days: 7,
            scan_concurrency: 2,
            plan_ttl_minutes: 10,
            large_file_threshold_mb: 100,
            duplicate_min_size_mb: 4,
            quarantine_auto_purge_days: 0,
            app_extra_dirs: Vec::new(),
            smart_scope_json: String::new(),
            scan_scope_json: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySummary {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub items_total: u32,
    pub items_completed: u32,
    pub items_skipped: u32,
    pub items_failed: u32,
    pub freed_bytes: u64,
    pub quarantined_bytes: u64,
    pub skipped_bytes: u64,
    pub failed_bytes: u64,
    pub observed_volume_delta_bytes: Option<i64>,
    pub hardlink_shared_bytes: u64,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItemView {
    pub seq: u32,
    pub candidate_id: String,
    pub project_name: String,
    pub profile_label: String,
    pub path: String,
    pub status: String,
    pub freed_bytes: u64,
    pub quarantined_bytes: u64,
    pub planned_bytes: u64,
    pub files_deleted: u64,
    pub action: Option<String>,
    pub source: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDetail {
    pub summary: HistorySummary,
    pub items: Vec<HistoryItemView>,
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn setting_get(conn: &Connection, key: &str) -> Result<Option<String>, AppError> {
    conn.query_row(
        "SELECT value FROM cleanup_settings WHERE key = ?1",
        [key],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(AppError::database)
}

fn setting_set(conn: &Connection, key: &str, value: &str) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO cleanup_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = ?3",
        params![key, value, now_rfc3339()],
    )?;
    Ok(())
}

pub fn load_settings(conn: &Connection) -> Result<CleanupSettings, AppError> {
    let mut settings = CleanupSettings::default();
    if let Some(raw) = setting_get(conn, "dev_roots")? {
        match serde_json::from_str::<Vec<String>>(&raw) {
            Ok(list) => settings.dev_roots = list,
            Err(e) => {
                eprintln!("[cleanup] invalid stored dev_roots ignored: {e}");
            }
        }
    }
    if let Some(raw) = setting_get(conn, "keep_days")? {
        if let Ok(value) = raw.parse::<u32>() {
            if value <= 365 {
                settings.keep_days = value;
            }
        }
    }
    if let Some(raw) = setting_get(conn, "scan_concurrency")? {
        if let Ok(value) = raw.parse::<u32>() {
            if (1..=4).contains(&value) {
                settings.scan_concurrency = value;
            }
        }
    }
    if let Some(raw) = setting_get(conn, "plan_ttl_minutes")? {
        if let Ok(value) = raw.parse::<u32>() {
            if (5..=60).contains(&value) {
                settings.plan_ttl_minutes = value;
            }
        }
    }
    if let Some(raw) = setting_get(conn, "large_file_threshold_mb")? {
        if let Ok(value) = raw.parse::<u32>() {
            if (1..=102400).contains(&value) {
                settings.large_file_threshold_mb = value;
            }
        }
    }
    if let Some(raw) = setting_get(conn, "duplicate_min_size_mb")? {
        if let Ok(value) = raw.parse::<u32>() {
            if value <= 102400 {
                settings.duplicate_min_size_mb = value;
            }
        }
    }
    if let Some(raw) = setting_get(conn, "quarantine_auto_purge_days")? {
        if let Ok(value) = raw.parse::<u32>() {
            // Quarantine is never auto-purged; any legacy non-zero value is
            // ignored and treated as "never" so nothing is silently deleted.
            if value == 0 {
                settings.quarantine_auto_purge_days = 0;
            }
        }
    }
    if let Some(raw) = setting_get(conn, "app_extra_dirs")? {
        if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
            settings.app_extra_dirs = list.into_iter().take(50).collect();
        }
    }
    if let Some(raw) = setting_get(conn, "smart_scope")? {
        settings.smart_scope_json = raw;
    }
    if let Some(raw) = setting_get(conn, "scan_scope")? {
        if raw.len() <= 100_000 {
            settings.scan_scope_json = raw;
        }
    }
    Ok(settings)
}

pub fn save_dev_roots(conn: &Connection, roots: &[String]) -> Result<(), AppError> {
    let raw = serde_json::to_string(roots)
        .map_err(|e| AppError::internal(format!("无法序列化开发目录: {e}")))?;
    setting_set(conn, "dev_roots", &raw)
}

pub fn save_settings(conn: &Connection, settings: &CleanupSettings) -> Result<(), AppError> {
    let roots = serde_json::to_string(&settings.dev_roots)
        .map_err(|e| AppError::internal(format!("无法序列化开发目录: {e}")))?;
    setting_set(conn, "dev_roots", &roots)?;
    setting_set(conn, "keep_days", &settings.keep_days.to_string())?;
    setting_set(
        conn,
        "scan_concurrency",
        &settings.scan_concurrency.to_string(),
    )?;
    setting_set(
        conn,
        "plan_ttl_minutes",
        &settings.plan_ttl_minutes.to_string(),
    )?;
    setting_set(
        conn,
        "large_file_threshold_mb",
        &settings.large_file_threshold_mb.to_string(),
    )?;
    setting_set(
        conn,
        "duplicate_min_size_mb",
        &settings.duplicate_min_size_mb.to_string(),
    )?;
    setting_set(
        conn,
        "quarantine_auto_purge_days",
        &settings.quarantine_auto_purge_days.to_string(),
    )?;
    let extras = serde_json::to_string(&settings.app_extra_dirs)
        .map_err(|e| AppError::internal(format!("无法序列化应用目录: {e}")))?;
    setting_set(conn, "app_extra_dirs", &extras)?;
    if !settings.smart_scope_json.is_empty() {
        setting_set(conn, "smart_scope", &settings.smart_scope_json)?;
    }
    if !settings.scan_scope_json.is_empty() {
        setting_set(conn, "scan_scope", &settings.scan_scope_json)?;
    }
    Ok(())
}

pub fn list_protections(conn: &Connection) -> Result<Vec<ProtectionRule>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, value, note FROM cleanup_protections ORDER BY created_at ASC, id ASC",
        )
        .map_err(AppError::database)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ProtectionRule {
                id: row.get(0)?,
                kind: row.get(1)?,
                value: row.get(2)?,
                note: row.get(3)?,
            })
        })
        .map_err(AppError::database)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(AppError::database)?);
    }
    Ok(out)
}

fn validate_protection(
    kind: &str,
    value: &str,
    note: Option<&str>,
) -> Result<(String, String, Option<String>), AppError> {
    let kind = kind.trim();
    if !matches!(kind, "path" | "pattern" | "exclude" | "app") {
        return Err(AppError::new(
            "INVALID_INPUT",
            "规则类型必须是路径、模式、排除路径或应用 Bundle ID",
        ));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "规则内容不能为空"));
    }
    if value.len() > 512 || value.contains('\0') {
        return Err(AppError::new("INVALID_INPUT", "规则内容无效或过长"));
    }
    let normalized = match kind {
        "path" | "exclude" => {
            let path = normalize_absolute(std::path::Path::new(value))
                .map_err(|m| AppError::new("INVALID_INPUT", m))?;
            if path == std::path::Path::new("/") {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "不能把整个磁盘根目录设为规则",
                ));
            }
            let final_path = if path.exists() {
                std::fs::canonicalize(&path).unwrap_or_else(|_| lexical_normalize(&path))
            } else {
                lexical_normalize(&path)
            };
            final_path.to_string_lossy().to_string()
        }
        _ => {
            if value.len() > 200 || value.chars().any(|c| c.is_control()) {
                return Err(AppError::new("INVALID_INPUT", "保护模式无效或过长"));
            }
            value.to_string()
        }
    };
    let note = note
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .map(|n| n.chars().take(200).collect::<String>());
    Ok((kind.to_string(), normalized, note))
}

pub fn add_protection(
    conn: &Connection,
    kind: &str,
    value: &str,
    note: Option<&str>,
) -> Result<ProtectionRule, AppError> {
    let (kind, value, note) = validate_protection(kind, value, note)?;
    let id = uuid::Uuid::new_v4().to_string();
    let created_at = now_rfc3339();
    let result = conn.execute(
        "INSERT INTO cleanup_protections (id, kind, value, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, kind, value, note, created_at],
    );
    match result {
        Ok(_) => Ok(ProtectionRule {
            id,
            kind,
            value,
            note,
        }),
        Err(rusqlite::Error::SqliteFailure(err, _))
            if err.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            Err(AppError::new("INVALID_INPUT", "该保护规则已存在"))
        }
        Err(e) => Err(AppError::database(e)),
    }
}

pub fn remove_protection(conn: &Connection, id: &str) -> Result<(), AppError> {
    if id.starts_with("builtin:") {
        return Err(AppError::new("PROTECTED", "内置保护规则不可移除"));
    }
    let changed = conn
        .execute("DELETE FROM cleanup_protections WHERE id = ?1", [id])
        .map_err(AppError::database)?;
    if changed == 0 {
        return Err(AppError::new("NOT_FOUND", "保护规则不存在"));
    }
    Ok(())
}

/// Mark history rows left `Running` by a previous process as interrupted.
/// Never resumes any old plan automatically.
pub fn mark_interrupted_history(conn: &Connection, finished_at: &str) -> Result<usize, AppError> {
    let tx = crate::storage::db::begin_write(conn).map_err(AppError::database)?;
    let rows = tx
        .execute(
            "UPDATE cleanup_history SET status = 'RecoveryRequired', finished_at = ?1 WHERE status = 'Running'",
            [finished_at],
        )
        .map_err(AppError::database)?;
    tx.execute(
        "UPDATE cleanup_history_items SET status = 'Interrupted', reason_code = 'INTERRUPTED',
             reason = '应用上次退出时执行被中断；不会自动继续，请重新扫描后处理'
         WHERE status IN ('Pending', 'Running')",
        [],
    )
    .map_err(AppError::database)?;
    // Per-item outcomes were persisted as they happened; rebuild the top-level
    // counters from them so already-completed items are not shown as zero.
    tx.execute(
        "UPDATE cleanup_history SET
            items_completed = (SELECT COUNT(*) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('completed', 'partially_completed')),
            items_skipped = (SELECT COUNT(*) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('skipped', 'blocked', 'cancelled')),
            items_failed = (SELECT COUNT(*) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('failed', 'interrupted')),
            freed_bytes = COALESCE((SELECT SUM(i.freed_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id), 0),
            quarantined_bytes = COALESCE((SELECT SUM(i.quarantined_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id), 0),
            skipped_bytes = COALESCE((SELECT SUM(i.planned_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('skipped', 'blocked', 'cancelled')), 0),
            failed_bytes = COALESCE((SELECT SUM(i.planned_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('failed', 'interrupted')), 0)
         WHERE status = 'RecoveryRequired'",
        rusqlite::params![],
    )
    .map_err(AppError::database)?;
    tx.commit().map_err(AppError::database)?;
    Ok(rows)
}

struct HistoryRow {
    id: String,
    project_name: String,
    profile_label: String,
    path: String,
    planned_bytes: u64,
}

fn plan_history_rows(plan: &Plan) -> Vec<HistoryRow> {
    let mut rows = Vec::new();
    for item in &plan.items {
        let c = &item.candidate;
        rows.push(HistoryRow {
            id: c.id.clone(),
            project_name: c.project_name.clone(),
            profile_label: c.profile_label.clone(),
            path: c.unit_path.clone(),
            planned_bytes: c.reclaimable_bytes,
        });
    }
    for item in &plan.asset_items {
        let c = &item.candidate;
        rows.push(HistoryRow {
            id: c.id.clone(),
            project_name: c.project_name.clone(),
            profile_label: format!("{} · {}", c.ecosystem, c.display_name),
            path: c.path.clone(),
            planned_bytes: c.reclaimable_bytes,
        });
    }
    for item in &plan.worktree_items {
        rows.push(HistoryRow {
            id: if item.action == "prune" {
                format!("wtp:{}", item.worktree_id)
            } else {
                format!("wt:{}", item.worktree_id)
            },
            project_name: item.repo_name.clone(),
            profile_label: if item.action == "prune" {
                format!("worktree prune · {}", item.name)
            } else {
                format!("worktree remove · {}", item.name)
            },
            path: item.path.clone(),
            planned_bytes: item.reclaimable_bytes,
        });
    }
    rows
}

fn plan_history_kind(plan: &Plan) -> &'static str {
    if plan.has_worktree_removals() {
        return "worktree_remove";
    }
    if plan.has_worktree_prunes() {
        return "worktree_prune";
    }
    let has_rust = !plan.items.is_empty();
    let has_assets = !plan.asset_items.is_empty();
    let assets_all_rust = has_assets
        && plan
            .asset_items
            .iter()
            .all(|i| i.candidate.ecosystem == "rust");
    match (has_rust, has_assets, assets_all_rust) {
        (true, true, true) => "rust_build",
        (true, true, false) => "mixed_cleanup",
        (true, false, _) => "rust_incremental",
        (false, true, true) => "rust_build",
        (false, true, false) => "ecosystem_cleanup",
        (false, false, _) => "cleanup",
    }
}

pub fn insert_history_running(
    conn: &Connection,
    plan: &Plan,
    started_at: &str,
) -> Result<(), AppError> {
    let rows = plan_history_rows(plan);
    let kind = plan_history_kind(plan);
    let tx = crate::storage::db::begin_write(conn).map_err(AppError::database)?;
    tx.execute(
        "INSERT INTO cleanup_history
            (id, kind, status, items_total, items_completed, items_skipped, items_failed,
             freed_bytes, skipped_bytes, failed_bytes, observed_volume_delta_bytes,
             hardlink_shared_bytes, started_at, finished_at, summary)
         VALUES (?1, ?2, 'Running', ?3, 0, 0, 0, 0, 0, 0, NULL, 0, ?4, NULL, NULL)",
        params![plan.id, kind, rows.len() as i64, started_at],
    )
    .map_err(AppError::database)?;
    for (seq, row) in rows.iter().enumerate() {
        tx.execute(
            "INSERT INTO cleanup_history_items
                (history_id, seq, candidate_id, project_name, profile_label, path, status,
                 freed_bytes, planned_bytes, files_deleted, reason_code, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'Pending', 0, ?7, 0, NULL, NULL)",
            params![
                plan.id,
                seq as i64,
                row.id,
                row.project_name,
                row.profile_label,
                row.path,
                row.planned_bytes as i64
            ],
        )
        .map_err(AppError::database)?;
    }
    tx.commit().map_err(AppError::database)?;
    Ok(())
}

/// Persist per-item progress before/after destructive work so a crash or panic
/// leaves an honest intermediate record instead of rewriting everything as
/// failed/completed at the end.
pub fn mark_history_item_running(
    conn: &Connection,
    history_id: &str,
    seq: usize,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_history_items SET status = 'Running' WHERE history_id = ?1 AND seq = ?2 AND status = 'Pending'",
        params![history_id, seq as i64],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn update_history_item_outcome(
    conn: &Connection,
    history_id: &str,
    seq: usize,
    outcome: &ItemOutcome,
) -> Result<(), AppError> {
    let changed = conn
        .execute(
            "UPDATE cleanup_history_items SET
                status = ?3, freed_bytes = ?4, files_deleted = ?5, reason_code = ?6, reason = ?7
             WHERE history_id = ?1 AND seq = ?2",
            params![
                history_id,
                seq as i64,
                outcome.status.as_str(),
                outcome.freed_bytes as i64,
                outcome.files_deleted as i64,
                outcome.reason_code,
                outcome.reason,
            ],
        )
        .map_err(AppError::database)?;
    if changed == 0 {
        return Err(AppError::internal(format!(
            "历史明细缺失：{} #{}",
            history_id, seq
        )));
    }
    Ok(())
}

fn plan_status_str(status: PlanState) -> &'static str {
    match status {
        PlanState::Pending => "Pending",
        PlanState::Running => "Running",
        PlanState::Completed => "Completed",
        PlanState::PartiallyCompleted => "PartiallyCompleted",
        PlanState::Cancelled => "Cancelled",
        PlanState::Failed => "Failed",
        PlanState::Expired => "Expired",
        PlanState::RecoveryRequired => "RecoveryRequired",
    }
}

pub fn finish_history(
    conn: &Connection,
    report: &ExecReport,
    finished_at: &str,
) -> Result<(), AppError> {
    let totals = &report.totals;
    let tx = crate::storage::db::begin_write(conn).map_err(AppError::database)?;
    let changed = tx
        .execute(
            "UPDATE cleanup_history SET
                status = ?2,
                items_completed = ?3,
                items_skipped = ?4,
                items_failed = ?5,
                freed_bytes = ?6,
                skipped_bytes = ?7,
                failed_bytes = ?8,
                observed_volume_delta_bytes = ?9,
                hardlink_shared_bytes = ?10,
                finished_at = ?11
             WHERE id = ?1",
            params![
                report.plan_id,
                plan_status_str(report.status),
                (totals.completed + totals.partially_completed) as i64,
                (totals.skipped + totals.blocked + totals.cancelled) as i64,
                (totals.failed + totals.interrupted) as i64,
                totals.freed_bytes as i64,
                totals.skipped_bytes as i64,
                totals.failed_bytes as i64,
                totals.observed_volume_delta_bytes,
                totals.shared_hardlink_bytes as i64,
                finished_at,
            ],
        )
        .map_err(AppError::database)?;
    if changed == 0 {
        return Err(AppError::new("NOT_FOUND", "清理历史记录不存在"));
    }
    for (seq, outcome) in report.outcomes.iter().enumerate() {
        let changed = tx
            .execute(
                "UPDATE cleanup_history_items SET
                    status = ?3,
                    freed_bytes = ?4,
                    files_deleted = ?5,
                    reason_code = ?6,
                    reason = ?7
                 WHERE history_id = ?1 AND seq = ?2",
                params![
                    report.plan_id,
                    seq as i64,
                    outcome.status.as_str(),
                    outcome.freed_bytes as i64,
                    outcome.files_deleted as i64,
                    outcome.reason_code,
                    outcome.reason,
                ],
            )
            .map_err(AppError::database)?;
        if changed == 0 {
            return Err(AppError::internal(format!(
                "历史明细缺失：{} #{}",
                report.plan_id, seq
            )));
        }
    }
    tx.commit().map_err(AppError::database)?;
    Ok(())
}

/// Record an execution failure/interruption without lying about items whose
/// outcome was already persisted. Unreported items become `Interrupted` (not
/// Completed, not silently Failed with 0 bytes).
pub fn fail_history_with_outcomes(
    conn: &Connection,
    plan: &Plan,
    outcomes: &[ItemOutcome],
    status: PlanState,
    _code: &str,
    message: &str,
    finished_at: &str,
) -> Result<(), AppError> {
    let rows = plan_history_rows(plan);
    let mut completed = 0u64;
    let mut skipped = 0u64;
    let mut failed = 0u64;
    let mut freed = 0u64;
    let mut skipped_bytes = 0u64;
    let mut failed_bytes = 0u64;
    for (seq, row) in rows.iter().enumerate() {
        let outcome = outcomes.get(seq);
        match outcome.map(|o| o.status) {
            Some(OutcomeStatus::Completed) => completed += 1,
            Some(OutcomeStatus::PartiallyCompleted) => completed += 1,
            Some(OutcomeStatus::Skipped)
            | Some(OutcomeStatus::Blocked)
            | Some(OutcomeStatus::Cancelled) => {
                skipped += 1;
                skipped_bytes = skipped_bytes.saturating_add(row.planned_bytes);
            }
            Some(OutcomeStatus::Failed) | Some(OutcomeStatus::Interrupted) | None => {
                failed += 1;
                failed_bytes = failed_bytes.saturating_add(row.planned_bytes);
            }
        }
        if let Some(o) = outcome {
            freed = freed.saturating_add(o.freed_bytes);
        }
    }
    let tx = crate::storage::db::begin_write(conn).map_err(AppError::database)?;
    tx.execute(
        "UPDATE cleanup_history SET status = ?2, items_completed = ?3, items_skipped = ?4,
             items_failed = ?5, freed_bytes = ?6, skipped_bytes = ?7, failed_bytes = ?8,
             finished_at = ?9, summary = ?10
         WHERE id = ?1",
        params![
            plan.id,
            plan_status_str(status),
            completed as i64,
            skipped as i64,
            failed as i64,
            freed as i64,
            skipped_bytes as i64,
            failed_bytes as i64,
            finished_at,
            message
        ],
    )
    .map_err(AppError::database)?;
    for (seq, row) in rows.iter().enumerate() {
        match outcomes.get(seq) {
            Some(outcome) => {
                tx.execute(
                    "UPDATE cleanup_history_items SET
                        status = ?3, freed_bytes = ?4, files_deleted = ?5, reason_code = ?6, reason = ?7
                     WHERE history_id = ?1 AND seq = ?2",
                    params![
                        plan.id,
                        seq as i64,
                        outcome.status.as_str(),
                        outcome.freed_bytes as i64,
                        outcome.files_deleted as i64,
                        outcome.reason_code,
                        outcome.reason,
                    ],
                )
                .map_err(AppError::database)?;
            }
            None => {
                tx.execute(
                    "UPDATE cleanup_history_items SET
                        status = 'interrupted', reason_code = 'INTERRUPTED',
                        reason = '执行异常中断；实际结果未知，请重新扫描核对，不会自动重放'
                     WHERE history_id = ?1 AND seq = ?2",
                    params![plan.id, seq as i64],
                )
                .map_err(AppError::database)?;
            }
        }
        let _ = row;
    }
    tx.commit().map_err(AppError::database)?;
    Ok(())
}

pub fn fail_history(
    conn: &Connection,
    plan: &Plan,
    code: &str,
    message: &str,
    finished_at: &str,
) -> Result<(), AppError> {
    fail_history_with_outcomes(
        conn,
        plan,
        &[],
        PlanState::Failed,
        code,
        message,
        finished_at,
    )
}

fn row_to_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistorySummary> {
    let freed: i64 = row.get(9)?;
    let skipped: i64 = row.get(10)?;
    let failed: i64 = row.get(11)?;
    let hardlink: i64 = row.get(13)?;
    let quarantined: i64 = row.get(15)?;
    Ok(HistorySummary {
        id: row.get(0)?,
        kind: row.get(1)?,
        status: row.get(2)?,
        started_at: row.get(7)?,
        finished_at: row.get(8)?,
        items_total: row.get::<_, i64>(3)?.max(0) as u32,
        items_completed: row.get::<_, i64>(4)?.max(0) as u32,
        items_skipped: row.get::<_, i64>(5)?.max(0) as u32,
        items_failed: row.get::<_, i64>(6)?.max(0) as u32,
        freed_bytes: freed.max(0) as u64,
        quarantined_bytes: quarantined.max(0) as u64,
        skipped_bytes: skipped.max(0) as u64,
        failed_bytes: failed.max(0) as u64,
        observed_volume_delta_bytes: row.get(12)?,
        hardlink_shared_bytes: hardlink.max(0) as u64,
        summary: row.get(14)?,
    })
}

const SUMMARY_COLS: &str = "id, kind, status, items_total, items_completed, items_skipped, items_failed, \
    started_at, finished_at, freed_bytes, skipped_bytes, failed_bytes, observed_volume_delta_bytes, \
    hardlink_shared_bytes, summary, quarantined_bytes";

pub fn list_history(conn: &Connection, limit: u32) -> Result<Vec<HistorySummary>, AppError> {
    let limit = limit.clamp(1, 200) as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM cleanup_history ORDER BY started_at DESC LIMIT ?1"
        ))
        .map_err(AppError::database)?;
    let rows = stmt
        .query_map([limit], row_to_summary)
        .map_err(AppError::database)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(AppError::database)?);
    }
    Ok(out)
}

pub fn history_detail(conn: &Connection, id: &str) -> Result<Option<HistoryDetail>, AppError> {
    let summary = conn
        .query_row(
            &format!("SELECT {SUMMARY_COLS} FROM cleanup_history WHERE id = ?1"),
            [id],
            row_to_summary,
        )
        .optional()
        .map_err(AppError::database)?;
    let Some(summary) = summary else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare(
            "SELECT seq, candidate_id, project_name, profile_label, path, status,
                    freed_bytes, planned_bytes, files_deleted, reason_code, reason,
                    quarantined_bytes, action, source
             FROM cleanup_history_items WHERE history_id = ?1 ORDER BY seq ASC",
        )
        .map_err(AppError::database)?;
    let rows = stmt
        .query_map([id], |row| {
            let seq: i64 = row.get(0)?;
            let freed: i64 = row.get(6)?;
            let planned: i64 = row.get(7)?;
            let deleted: i64 = row.get(8)?;
            let quarantined: i64 = row.get(11)?;
            Ok(HistoryItemView {
                seq: seq.max(0) as u32,
                candidate_id: row.get(1)?,
                project_name: row.get(2)?,
                profile_label: row.get(3)?,
                path: row.get(4)?,
                status: row.get(5)?,
                freed_bytes: freed.max(0) as u64,
                quarantined_bytes: quarantined.max(0) as u64,
                planned_bytes: planned.max(0) as u64,
                files_deleted: deleted.max(0) as u64,
                action: row.get(12)?,
                source: row.get(13)?,
                reason_code: row.get(9)?,
                reason: row.get(10)?,
            })
        })
        .map_err(AppError::database)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(AppError::database)?);
    }
    Ok(Some(HistoryDetail { summary, items }))
}

#[derive(Debug, Clone)]
pub struct StoredScanSnapshot {
    pub saved_at: String,
    pub scanner_version: String,
    pub rules_fp: String,
    pub roots_json: String,
    pub scan_id: String,
    pub snapshot_json: String,
}

/// Persist the latest completed scan view (display-only; never used to
/// authorize cleanup without a fresh scan or local refresh).
pub fn save_scan_snapshot(
    conn: &Connection,
    snapshot_json: &str,
    scan_id: &str,
    scanner_version: &str,
    rules_fp: &str,
    roots_json: &str,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO cleanup_scan_snapshots
            (id, saved_at, scanner_version, rules_fp, roots_json, scan_id, snapshot_json)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
            saved_at = excluded.saved_at,
            scanner_version = excluded.scanner_version,
            rules_fp = excluded.rules_fp,
            roots_json = excluded.roots_json,
            scan_id = excluded.scan_id,
            snapshot_json = excluded.snapshot_json",
        params![
            now_rfc3339(),
            scanner_version,
            rules_fp,
            roots_json,
            scan_id,
            snapshot_json
        ],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn load_scan_snapshot(conn: &Connection) -> Result<Option<StoredScanSnapshot>, AppError> {
    conn.query_row(
        "SELECT saved_at, scanner_version, rules_fp, roots_json, scan_id, snapshot_json
         FROM cleanup_scan_snapshots WHERE id = 1",
        [],
        |row| {
            Ok(StoredScanSnapshot {
                saved_at: row.get(0)?,
                scanner_version: row.get(1)?,
                rules_fp: row.get(2)?,
                roots_json: row.get(3)?,
                scan_id: row.get(4)?,
                snapshot_json: row.get(5)?,
            })
        },
    )
    .optional()
    .map_err(AppError::database)
}

// ===========================================================================
// R3–Final: quarantine journal and generic file-plan history
// ===========================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineEntry {
    pub entry_id: String,
    pub plan_id: String,
    pub item_id: String,
    /// file | dir
    pub kind: String,
    pub source: String,
    pub title: String,
    pub category: String,
    pub rule_id: String,
    pub risk: String,
    pub reason: String,
    pub original_path: String,
    pub quarantine_path: String,
    pub dev: i64,
    pub ino: i64,
    pub bytes: i64,
    pub logical_bytes: i64,
    pub files: i64,
    /// moving | quarantined | restored | purged | failed | recovery_required
    pub state: String,
    pub error: Option<String>,
    pub created_at: String,
    pub restored_at: Option<String>,
    pub purged_at: Option<String>,
    pub lossy: bool,
}

const QUARANTINE_COLS: &str =
    "entry_id, plan_id, item_id, kind, source, title, category, rule_id, \
    risk, reason, original_path, quarantine_path, dev, ino, bytes, logical_bytes, files, state, \
    error, created_at, restored_at, purged_at, lossy";

fn row_to_quarantine(row: &rusqlite::Row<'_>) -> rusqlite::Result<QuarantineEntry> {
    Ok(QuarantineEntry {
        entry_id: row.get(0)?,
        plan_id: row.get(1)?,
        item_id: row.get(2)?,
        kind: row.get(3)?,
        source: row.get(4)?,
        title: row.get(5)?,
        category: row.get(6)?,
        rule_id: row.get(7)?,
        risk: row.get(8)?,
        reason: row.get(9)?,
        original_path: row.get(10)?,
        quarantine_path: row.get(11)?,
        dev: row.get(12)?,
        ino: row.get(13)?,
        bytes: row.get(14)?,
        logical_bytes: row.get(15)?,
        files: row.get(16)?,
        state: row.get(17)?,
        error: row.get(18)?,
        created_at: row.get(19)?,
        restored_at: row.get(20)?,
        purged_at: row.get(21)?,
        lossy: row.get::<_, i64>(22)? != 0,
    })
}

pub fn insert_quarantine(conn: &Connection, e: &QuarantineEntry) -> Result<(), AppError> {
    conn.execute(
        &format!(
            "INSERT INTO cleanup_quarantine ({QUARANTINE_COLS})
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)"
        ),
        params![
            e.entry_id,
            e.plan_id,
            e.item_id,
            e.kind,
            e.source,
            e.title,
            e.category,
            e.rule_id,
            e.risk,
            e.reason,
            e.original_path,
            e.quarantine_path,
            e.dev,
            e.ino,
            e.bytes,
            e.logical_bytes,
            e.files,
            e.state,
            e.error,
            e.created_at,
            e.restored_at,
            e.purged_at,
            if e.lossy { 1 } else { 0 }
        ],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn quarantine_mark_quarantined(
    conn: &Connection,
    entry_id: &str,
    quarantine_path: &str,
    dev: i64,
    ino: i64,
    bytes: i64,
    logical_bytes: i64,
    files: i64,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_quarantine SET state = 'quarantined', quarantine_path = ?2, dev = ?3,
             ino = ?4, bytes = ?5, logical_bytes = ?6, files = ?7, error = NULL
         WHERE entry_id = ?1",
        params![
            entry_id,
            quarantine_path,
            dev,
            ino,
            bytes,
            logical_bytes,
            files
        ],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn quarantine_mark_state(
    conn: &Connection,
    entry_id: &str,
    state: &str,
    error: Option<&str>,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_quarantine SET state = ?2, error = ?3 WHERE entry_id = ?1",
        params![entry_id, state, error],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn quarantine_mark_restored(
    conn: &Connection,
    entry_id: &str,
    at: &str,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_quarantine SET state = 'restored', restored_at = ?2, error = NULL WHERE entry_id = ?1",
        params![entry_id, at],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn quarantine_mark_purged(conn: &Connection, entry_id: &str, at: &str) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_quarantine SET state = 'purged', purged_at = ?2, error = NULL WHERE entry_id = ?1",
        params![entry_id, at],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn quarantine_get(
    conn: &Connection,
    entry_id: &str,
) -> Result<Option<QuarantineEntry>, AppError> {
    conn.query_row(
        &format!("SELECT {QUARANTINE_COLS} FROM cleanup_quarantine WHERE entry_id = ?1"),
        [entry_id],
        row_to_quarantine,
    )
    .optional()
    .map_err(AppError::database)
}

pub fn quarantine_list(conn: &Connection, limit: u32) -> Result<Vec<QuarantineEntry>, AppError> {
    let limit = limit.clamp(1, 1000) as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {QUARANTINE_COLS} FROM cleanup_quarantine ORDER BY created_at DESC, entry_id ASC LIMIT ?1"
        ))
        .map_err(AppError::database)?;
    let rows = stmt
        .query_map([limit], row_to_quarantine)
        .map_err(AppError::database)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(AppError::database)?);
    }
    Ok(out)
}

/// Every quarantine record (no cap). Used by startup reconciliation so old
/// in-flight rows beyond the UI page size are never stranded.
pub fn quarantine_list_all(conn: &Connection) -> Result<Vec<QuarantineEntry>, AppError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {QUARANTINE_COLS} FROM cleanup_quarantine ORDER BY created_at DESC, entry_id ASC"
        ))
        .map_err(AppError::database)?;
    let rows = stmt
        .query_map([], row_to_quarantine)
        .map_err(AppError::database)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(AppError::database)?);
    }
    Ok(out)
}

/// Total number of quarantine records (including restored/purged history).
pub fn quarantine_count(conn: &Connection) -> Result<u32, AppError> {
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM cleanup_quarantine", [], |r| r.get(0))
        .map_err(AppError::database)?;
    Ok(count.max(0) as u32)
}

/// One page of quarantine records ordered newest-first.
pub fn quarantine_list_page(
    conn: &Connection,
    offset: u32,
    limit: u32,
) -> Result<Vec<QuarantineEntry>, AppError> {
    let limit = limit.clamp(1, 500) as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {QUARANTINE_COLS} FROM cleanup_quarantine ORDER BY created_at DESC, entry_id ASC LIMIT ?1 OFFSET ?2"
        ))
        .map_err(AppError::database)?;
    let rows = stmt
        .query_map([limit, offset as i64], row_to_quarantine)
        .map_err(AppError::database)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(AppError::database)?);
    }
    Ok(out)
}

/// Active quarantine footprint: everything still occupying disk (quarantined,
/// in-flight moving or recovery_required).
pub fn quarantine_usage(conn: &Connection) -> Result<(u32, u64), AppError> {
    let row: (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM cleanup_quarantine
             WHERE state IN ('quarantined', 'moving', 'recovery_required', 'purging', 'restoring')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(AppError::database)?;
    Ok((row.0.max(0) as u32, row.1.max(0) as u64))
}

#[derive(Debug, Clone)]
pub struct FileHistoryItemInput {
    pub item_id: String,
    pub title: String,
    pub source: String,
    pub action: String,
    pub path: String,
    pub planned_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct FileHistoryOutcome {
    pub status: &'static str,
    pub freed_bytes: u64,
    pub quarantined_bytes: u64,
    pub files_deleted: u64,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
}

pub fn insert_file_history_running(
    conn: &Connection,
    id: &str,
    kind: &str,
    started_at: &str,
    items: &[FileHistoryItemInput],
) -> Result<(), AppError> {
    let tx = crate::storage::db::begin_write(conn).map_err(AppError::database)?;
    tx.execute(
        "INSERT INTO cleanup_history
            (id, kind, status, items_total, items_completed, items_skipped, items_failed,
             freed_bytes, quarantined_bytes, skipped_bytes, failed_bytes, observed_volume_delta_bytes,
             hardlink_shared_bytes, started_at, finished_at, summary)
         VALUES (?1, ?2, 'Running', ?3, 0, 0, 0, 0, 0, 0, 0, NULL, 0, ?4, NULL, NULL)",
        params![id, kind, items.len() as i64, started_at],
    )
    .map_err(AppError::database)?;
    for (seq, item) in items.iter().enumerate() {
        tx.execute(
            "INSERT INTO cleanup_history_items
                (history_id, seq, candidate_id, project_name, profile_label, path, status,
                 freed_bytes, planned_bytes, files_deleted, quarantined_bytes, action, source,
                 reason_code, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'Pending', 0, ?7, 0, 0, ?8, ?9, NULL, NULL)",
            params![
                id,
                seq as i64,
                item.item_id,
                item.title,
                item.action,
                item.path,
                item.planned_bytes as i64,
                item.action,
                item.source
            ],
        )
        .map_err(AppError::database)?;
    }
    tx.commit().map_err(AppError::database)?;
    Ok(())
}

pub fn mark_file_history_item_running(
    conn: &Connection,
    history_id: &str,
    seq: usize,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_history_items SET status = 'Running' WHERE history_id = ?1 AND seq = ?2 AND status = 'Pending'",
        params![history_id, seq as i64],
    )
    .map_err(AppError::database)?;
    Ok(())
}

pub fn update_file_history_item(
    conn: &Connection,
    history_id: &str,
    seq: usize,
    outcome: &FileHistoryOutcome,
) -> Result<(), AppError> {
    let changed = conn
        .execute(
            "UPDATE cleanup_history_items SET
                status = ?3, freed_bytes = ?4, quarantined_bytes = ?5, files_deleted = ?6,
                reason_code = ?7, reason = ?8
             WHERE history_id = ?1 AND seq = ?2",
            params![
                history_id,
                seq as i64,
                outcome.status,
                outcome.freed_bytes as i64,
                outcome.quarantined_bytes as i64,
                outcome.files_deleted as i64,
                outcome.reason_code,
                outcome.reason,
            ],
        )
        .map_err(AppError::database)?;
    if changed == 0 {
        return Err(AppError::internal(format!(
            "历史明细缺失：{} #{}",
            history_id, seq
        )));
    }
    Ok(())
}

/// Recompute counters from items and finalize a generic file-plan history row.
pub fn finish_file_history(
    conn: &Connection,
    id: &str,
    status: &str,
    finished_at: &str,
    observed_delta: Option<i64>,
    summary: Option<&str>,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE cleanup_history SET
            status = ?2,
            items_completed = (SELECT COUNT(*) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('completed', 'partially_completed')),
            items_skipped = (SELECT COUNT(*) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('skipped', 'blocked', 'cancelled')),
            items_failed = (SELECT COUNT(*) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('failed', 'interrupted')),
            freed_bytes = COALESCE((SELECT SUM(i.freed_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id), 0),
            quarantined_bytes = COALESCE((SELECT SUM(i.quarantined_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id), 0),
            skipped_bytes = COALESCE((SELECT SUM(i.planned_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('skipped', 'blocked', 'cancelled')), 0),
            failed_bytes = COALESCE((SELECT SUM(i.planned_bytes) FROM cleanup_history_items i
                WHERE i.history_id = cleanup_history.id
                  AND LOWER(i.status) IN ('failed', 'interrupted')), 0),
            observed_volume_delta_bytes = ?3,
            finished_at = ?4,
            summary = ?5
         WHERE id = ?1",
        params![id, status, observed_delta, finished_at, summary],
    )
    .map_err(AppError::database)?;
    Ok(())
}

/// Single-item history row used for explicit restore attempts.
pub fn insert_restore_history(
    conn: &Connection,
    id: &str,
    status: &str,
    path: &str,
    title: &str,
    reason_code: Option<&str>,
    reason: Option<&str>,
    summary: Option<&str>,
    at: &str,
) -> Result<(), AppError> {
    let tx = crate::storage::db::begin_write(conn).map_err(AppError::database)?;
    let completed = if status == "Completed" { 1 } else { 0 };
    let failed = if matches!(status, "Failed" | "RecoveryRequired") {
        1
    } else {
        0
    };
    let skipped = if status == "Skipped" { 1 } else { 0 };
    tx.execute(
        "INSERT INTO cleanup_history
            (id, kind, status, items_total, items_completed, items_skipped, items_failed,
             freed_bytes, quarantined_bytes, skipped_bytes, failed_bytes, observed_volume_delta_bytes,
             hardlink_shared_bytes, started_at, finished_at, summary)
         VALUES (?1, 'restore', ?2, 1, ?3, ?4, ?5, 0, 0, 0, 0, NULL, 0, ?6, ?6, ?7)",
        params![id, status, completed, skipped, failed, at, summary],
    )
    .map_err(AppError::database)?;
    tx.execute(
        "INSERT INTO cleanup_history_items
            (history_id, seq, candidate_id, project_name, profile_label, path, status,
             freed_bytes, planned_bytes, files_deleted, quarantined_bytes, action, source,
             reason_code, reason)
         VALUES (?1, 0, 'restore', ?2, 'restore', ?3, ?4, 0, 0, 0, 0, 'restore', 'quarantine', ?5, ?6)",
        params![id, title, path, status, reason_code, reason],
    )
    .map_err(AppError::database)?;
    tx.commit().map_err(AppError::database)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxlayer_cleanup::types::{
        Candidate, ExecReport, ExecTotals, FileIdentity, ItemOutcome, LockSnapshot, OutcomeStatus,
        PlanItem, PlanState, PlanTotals, UnitFile, UnitSnapshot,
    };
    use rusqlite::Connection;

    fn temp_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    fn candidate(id: &str, bytes: u64) -> Candidate {
        Candidate {
            id: id.into(),
            project_id: "p1".into(),
            project_name: "demo".into(),
            root: "/tmp".into(),
            manifest_path: "/tmp/demo/Cargo.toml".into(),
            workspace_root: "/tmp/demo".into(),
            target_dir: "/tmp/demo/target".into(),
            build_dir: "/tmp/demo/target".into(),
            profile_dir: "/tmp/demo/target/debug".into(),
            profile_label: "debug".into(),
            triple: None,
            unit_path: format!("/tmp/demo/target/debug/incremental/c-1/s-{id}"),
            unit_name: format!("s-{id}"),
            crate_unit_name: "c-1".into(),
            snapshot: UnitSnapshot {
                dev: 1,
                ino: 2,
                dir_mtime_ns: 3,
                files: vec![UnitFile {
                    name: "a.o".into(),
                    dev: 1,
                    ino: 9,
                    size: bytes,
                    mtime_ns: 1,
                    nlink: 1,
                    blocks: bytes / 512,
                }],
                allocated_bytes: bytes,
                logical_bytes: bytes,
                newest_mtime_ms: 1,
            },
            lock: LockSnapshot {
                path: "/tmp/demo/target/debug/.cargo-lock".into(),
                identity: FileIdentity {
                    dev: 1,
                    ino: 1,
                    ino_hi: 0,
                    size: 0,
                    mtime_ns: 0,
                    nlink: 1,
                    blocks: 0,
                    regular: true,
                },
            },
            target_lock: None,
            locks: Vec::new(),
            allocated_bytes: bytes,
            reclaimable_bytes: bytes,
            shared_hardlink_bytes: 0,
            logical_bytes: bytes,
            files: 1,
            newest_mtime_ms: 1,
            default_selected: true,
            evidence_level: "RUNTIME_VERIFIED".into(),
            cargo_version: "1.95.0".into(),
            toolchain_pin: None,
        }
    }

    fn test_plan() -> Plan {
        Plan {
            id: "plan-1".into(),
            scan_id: "scan-1".into(),
            generation: 1,
            created_at_ms: 1,
            expires_at_ms: 1000,
            confirm_token: "token".into(),
            items: vec![PlanItem {
                candidate: candidate("s-abc", 4096),
            }],
            asset_items: Vec::new(),
            worktree_items: Vec::new(),
            skipped: Vec::new(),
            totals: PlanTotals {
                item_count: 1,
                freed_bytes: 4096,
            },
            state: PlanState::Pending,
        }
    }

    #[test]
    fn additive_tables_created_without_touching_existing_data() {
        let conn = temp_db();
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at) VALUES ('lang', 'zh', 'now')",
            [],
        )
        .unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        let value: String = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'lang'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, "zh");
        for table in [
            "cleanup_settings",
            "cleanup_protections",
            "cleanup_history",
            "cleanup_history_items",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "missing table {table}");
        }
    }

    #[test]
    fn interrupted_failure_preserves_already_completed_items() {
        let conn = temp_db();
        let mut plan = test_plan();
        plan.items.push(PlanItem {
            candidate: candidate("s-def", 8192),
        });
        plan.totals = PlanTotals {
            item_count: 2,
            freed_bytes: 12288,
        };
        insert_history_running(&conn, &plan, "2026-01-01T00:00:00Z").unwrap();
        let completed = ItemOutcome {
            candidate_id: "s-abc".into(),
            project_id: "p1".into(),
            project_name: "demo".into(),
            item_kind: "rust_incremental".into(),
            profile_label: "debug".into(),
            triple: None,
            unit_path: plan.items[0].candidate.unit_path.clone(),
            profile_dir: plan.items[0].candidate.profile_dir.clone(),
            status: OutcomeStatus::Completed,
            reason_code: Some("COMPLETED".into()),
            reason: Some("done".into()),
            freed_bytes: 4096,
            planned_bytes: 4096,
            allocated_bytes: 4096,
            files_deleted: 1,
            files_remaining: 0,
            shared_hardlink_bytes: 0,
        };
        mark_history_item_running(&conn, &plan.id, 1).unwrap();
        update_history_item_outcome(&conn, &plan.id, 0, &completed).unwrap();
        fail_history_with_outcomes(
            &conn,
            &plan,
            &[
                completed,
                ItemOutcome {
                    candidate_id: "s-def".into(),
                    project_id: "p1".into(),
                    project_name: "demo".into(),
                    item_kind: "rust_incremental".into(),
                    profile_label: "debug".into(),
                    triple: None,
                    unit_path: plan.items[1].candidate.unit_path.clone(),
                    profile_dir: plan.items[1].candidate.profile_dir.clone(),
                    status: OutcomeStatus::Interrupted,
                    reason_code: Some("INTERRUPTED".into()),
                    reason: Some("interrupted".into()),
                    freed_bytes: 0,
                    planned_bytes: 8192,
                    allocated_bytes: 8192,
                    files_deleted: 0,
                    files_remaining: 1,
                    shared_hardlink_bytes: 0,
                },
            ],
            PlanState::RecoveryRequired,
            "INTERNAL",
            "panic",
            "2026-01-01T00:00:01Z",
        )
        .unwrap();
        let detail = history_detail(&conn, &plan.id).unwrap().unwrap();
        assert_eq!(detail.summary.status, "RecoveryRequired");
        assert_eq!(detail.summary.items_completed, 1);
        assert_eq!(detail.summary.items_failed, 1);
        assert_eq!(detail.items[0].status, "completed");
        assert_eq!(detail.items[1].status, "interrupted");
        assert_eq!(detail.items[0].freed_bytes, 4096);
    }

    #[test]
    fn interrupted_history_recomputes_summary_from_persisted_items() {
        let conn = temp_db();
        let mut plan = test_plan();
        plan.items.push(PlanItem {
            candidate: candidate("s-def", 8192),
        });
        plan.totals = PlanTotals {
            item_count: 2,
            freed_bytes: 12288,
        };
        insert_history_running(&conn, &plan, "2026-01-01T00:00:00Z").unwrap();
        mark_history_item_running(&conn, &plan.id, 0).unwrap();
        mark_history_item_running(&conn, &plan.id, 1).unwrap();
        let completed = ItemOutcome {
            candidate_id: "s-abc".into(),
            project_id: "p1".into(),
            project_name: "demo".into(),
            item_kind: "rust_incremental".into(),
            profile_label: "debug".into(),
            triple: None,
            unit_path: plan.items[0].candidate.unit_path.clone(),
            profile_dir: plan.items[0].candidate.profile_dir.clone(),
            status: OutcomeStatus::Completed,
            reason_code: Some("COMPLETED".into()),
            reason: Some("done".into()),
            freed_bytes: 4096,
            planned_bytes: 4096,
            allocated_bytes: 4096,
            files_deleted: 1,
            files_remaining: 0,
            shared_hardlink_bytes: 0,
        };
        update_history_item_outcome(&conn, &plan.id, 0, &completed).unwrap();
        crate::cleanup::store::mark_interrupted_history(&conn, "2026-01-01T00:00:09Z").unwrap();
        let detail = history_detail(&conn, &plan.id).unwrap().unwrap();
        assert_eq!(detail.summary.status, "RecoveryRequired");
        assert_eq!(detail.summary.items_completed, 1);
        assert_eq!(detail.summary.items_failed, 1);
        assert_eq!(detail.summary.freed_bytes, 4096);
        assert_eq!(detail.items[0].status, "completed");
        assert_eq!(detail.items[1].status, "Interrupted");
    }

    #[test]
    fn settings_roundtrip_and_ranges() {
        let conn = temp_db();
        let defaults = load_settings(&conn).unwrap();
        assert_eq!(defaults, CleanupSettings::default());
        save_dev_roots(&conn, &["/tmp/a".into(), "/tmp/b".into()]).unwrap();
        let mut next = CleanupSettings {
            dev_roots: vec!["/tmp/a".into(), "/tmp/b".into()],
            keep_days: 0,
            scan_concurrency: 4,
            plan_ttl_minutes: 30,
            large_file_threshold_mb: 256,
            duplicate_min_size_mb: 8,
            quarantine_auto_purge_days: 0,
            app_extra_dirs: vec!["/tmp/extra-apps".into()],
            smart_scope_json: "{\"temp\":false}".into(),
            scan_scope_json: String::new(),
        };
        save_settings(&conn, &next).unwrap();
        let loaded = load_settings(&conn).unwrap();
        assert_eq!(loaded, next);
        // Out-of-range stored values fall back to defaults instead of misbehaving.
        conn.execute(
            "UPDATE cleanup_settings SET value='999' WHERE key='keep_days'",
            [],
        )
        .unwrap();
        next.keep_days = 7;
        assert_eq!(load_settings(&conn).unwrap(), next);
    }

    #[test]
    fn protections_validate_dedupe_and_never_remove_builtin() {
        let conn = temp_db();
        let rule = add_protection(&conn, "path", "/tmp/project/target", Some("keep")).unwrap();
        assert_eq!(rule.value, "/tmp/project/target");
        assert!(add_protection(&conn, "path", "/tmp/project/target/", None).is_err());
        assert!(add_protection(&conn, "path", "relative/path", None).is_err());
        assert!(add_protection(&conn, "pattern", "", None).is_err());
        assert!(add_protection(&conn, "unknown", "/tmp/x", None).is_err());
        let exclude = add_protection(&conn, "exclude", "/tmp/old", None).unwrap();
        assert_eq!(list_protections(&conn).unwrap().len(), 2);
        assert_eq!(
            remove_protection(&conn, "builtin:secrets")
                .unwrap_err()
                .code,
            "PROTECTED"
        );
        remove_protection(&conn, &rule.id).unwrap();
        remove_protection(&conn, &exclude.id).unwrap();
        assert!(list_protections(&conn).unwrap().is_empty());
        assert_eq!(
            remove_protection(&conn, "missing").unwrap_err().code,
            "NOT_FOUND"
        );
    }

    #[test]
    fn history_running_then_finish_and_interrupted_recovery() {
        let conn = temp_db();
        let plan = test_plan();
        insert_history_running(&conn, &plan, "2026-01-01T00:00:00Z").unwrap();
        let report = ExecReport {
            plan_id: plan.id.clone(),
            status: PlanState::PartiallyCompleted,
            started_at_ms: 1,
            finished_at_ms: 2,
            outcomes: vec![ItemOutcome {
                candidate_id: "s-abc".into(),
                project_id: "p1".into(),
                project_name: "demo".into(),
                item_kind: "rust_incremental".into(),
                profile_label: "debug".into(),
                triple: None,
                unit_path: plan.items[0].candidate.unit_path.clone(),
                profile_dir: plan.items[0].candidate.profile_dir.clone(),
                status: OutcomeStatus::Skipped,
                reason_code: Some("DIR_CHANGED".into()),
                reason: Some("changed".into()),
                freed_bytes: 0,
                planned_bytes: 4096,
                allocated_bytes: 4096,
                files_deleted: 0,
                files_remaining: 1,
                shared_hardlink_bytes: 0,
            }],
            totals: ExecTotals {
                total: 1,
                processed: 1,
                skipped: 1,
                skipped_bytes: 4096,
                planned_bytes: 4096,
                observed_volume_delta_bytes: Some(123),
                ..Default::default()
            },
        };
        finish_history(&conn, &report, "2026-01-01T00:00:01Z").unwrap();
        let list = list_history(&conn, 10).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, "PartiallyCompleted");
        assert_eq!(list[0].items_skipped, 1);
        assert_eq!(list[0].freed_bytes, 0);
        assert_eq!(list[0].observed_volume_delta_bytes, Some(123));
        let detail = history_detail(&conn, &plan.id).unwrap().unwrap();
        assert_eq!(detail.items.len(), 1);
        assert_eq!(detail.items[0].status, "skipped");
        assert_eq!(detail.items[0].reason_code.as_deref(), Some("DIR_CHANGED"));
        assert!(history_detail(&conn, "missing").unwrap().is_none());

        // A second plan left Running is marked interrupted on next startup, never resumed.
        let mut plan2 = test_plan();
        plan2.id = "plan-2".into();
        insert_history_running(&conn, &plan2, "2026-01-02T00:00:00Z").unwrap();
        let recovered = mark_interrupted_history(&conn, "2026-01-03T00:00:00Z").unwrap();
        assert_eq!(recovered, 1);
        let list = list_history(&conn, 10).unwrap();
        let interrupted = list.iter().find(|h| h.id == "plan-2").unwrap();
        assert_eq!(interrupted.status, "RecoveryRequired");
        let detail = history_detail(&conn, "plan-2").unwrap().unwrap();
        assert_eq!(detail.items[0].status, "Interrupted");
        assert_eq!(detail.items[0].reason_code.as_deref(), Some("INTERRUPTED"));
    }

    #[test]
    fn scan_snapshot_table_roundtrip_and_overwrite() {
        let conn = temp_db();
        assert!(load_scan_snapshot(&conn).unwrap().is_none());
        save_scan_snapshot(&conn, "{\"a\":1}", "s1", "r2.1-1", "fp1", "[\"/tmp\"]").unwrap();
        let got = load_scan_snapshot(&conn).unwrap().unwrap();
        assert_eq!(got.snapshot_json, "{\"a\":1}");
        assert_eq!(got.scan_id, "s1");
        assert_eq!(got.scanner_version, "r2.1-1");
        assert_eq!(got.rules_fp, "fp1");
        assert_eq!(got.roots_json, "[\"/tmp\"]");
        assert!(!got.saved_at.is_empty());
        save_scan_snapshot(&conn, "{\"a\":2}", "s2", "r2.1-1", "fp2", "[\"/tmp\"]").unwrap();
        let got = load_scan_snapshot(&conn).unwrap().unwrap();
        assert_eq!(got.snapshot_json, "{\"a\":2}");
        assert_eq!(got.scan_id, "s2");
        assert_eq!(got.rules_fp, "fp2");
    }
}
