use rusqlite::Connection;

use crate::errors::AppError;

/// 当前 schema 版本。每加一段新迁移就 +1,放到 `run_versioned_migrations`
/// 里 match 上对应的 version。读 `PRAGMA user_version` 决定该跑哪些。
///
/// **只加 nullable / 带默认值列的改动不要 bump**:2.0.5 及更早版本遇到更高的
/// user_version 会拒绝启动,bump 会让降级用户打不开库。这类列放到
/// `ensure_additive_columns` 里用 has_column 幂等补齐。
const CURRENT_SCHEMA_VERSION: u32 = 12;

fn get_user_version(conn: &Connection) -> Result<u32, AppError> {
    let v: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(v)
}

fn set_user_version(conn: &Connection, v: u32) -> Result<(), AppError> {
    // PRAGMA 不支持 ?  参数,只能拼字符串。v 是内部常量,无注入风险。
    conn.execute_batch(&format!("PRAGMA user_version = {v};"))?;
    Ok(())
}

/// 主入口:按 `PRAGMA user_version` 跳过已应用的迁移。
///
/// - v0(默认):说明要么是新装,要么是 1.3.6 及更早版本——schema 由
///   `legacy_baseline_v1` 用 `IF NOT EXISTS` / `is_ok` 探嗅式迁移建出来。跑一次,
///   再 `set_user_version(1)`。对老用户:跑一次幂等无副作用;对新用户:从零建好。
/// - v1+:跳过 baseline,只跑 `run_versioned_migrations` 里 version > current 的步骤。
///
/// 以后再加迁移:CURRENT_SCHEMA_VERSION + 1,在 `run_versioned_migrations` 加
/// 对应 match arm,**不要**改 legacy_baseline_v1(保持已发布版本里的语义)。
pub fn run_migrations(conn: &Connection) -> Result<(), AppError> {
    let current = get_user_version(conn)?;

    // 降级保护:用户装了新版(写了更高 user_version)又回退到旧版 app 时,
    // 旧 app 看到高于自己认知的 schema 会读到不存在的列、静默出错。明确报错而不是硬跑。
    if current > CURRENT_SCHEMA_VERSION {
        return Err(AppError::internal(format!(
            "数据库 schema 版本 {current} 高于当前应用支持的 {CURRENT_SCHEMA_VERSION},请升级 MuxLayer 后再启动"
        )));
    }

    if current < 1 {
        run_versioned_step(conn, 1, legacy_baseline_v1)?;
    }

    run_versioned_migrations(conn, current.max(1))?;

    // 必须一开始就排队拿写锁:先读 PRAGMA 再写时,并发初始化会在 WAL 下
    // 触发 SQLITE_BUSY_SNAPSHOT,该错误不走 busy_timeout,导致偶发 database is locked。
    let tx = crate::storage::db::begin_write(conn)?;
    ensure_additive_columns(&tx)?;
    ensure_additive_tables(&tx)?;
    // 每次启动都补齐 catalog 新增模型的默认价(INSERT OR IGNORE,幂等)。
    // 之前只在 legacy_baseline_v1(新装)里跑,存量用户永远拿不到新模型默认价,
    // cost 一直 NULL、预算闸门看不到花费。
    // 历史 NULL cost 的回填不在这里做:大库全表扫描会拖慢启动,改由启动后的后台任务
    // 调 `pricing::backfill_costs`(此时所有列已就绪,每次启动重试直到补完)。
    crate::storage::pricing::ensure_defaults(&tx)?;
    crate::storage::pricing::migrate_legacy_custom_prices(&tx)?;
    rename_retired_deepseek_models(&tx)?;
    enable_deepseek_native_responses(&tx)?;
    tx.commit()?;

    // 防御性自检:跑完所有迁移后,user_version 必须等于 CURRENT_SCHEMA_VERSION。
    // 不等说明加了新 version 但忘了在 `run_versioned_migrations` 里 set_user_version,
    // 或 set 错值。debug build 直接 panic 提示;release 静默(避免锁死用户启动)。
    let final_version = get_user_version(conn)?;
    debug_assert_eq!(
        final_version, CURRENT_SCHEMA_VERSION,
        "schema version drift: expected {CURRENT_SCHEMA_VERSION}, got {final_version}"
    );

    Ok(())
}

/// 一个版本步骤 + user_version bump 放在同一事务里(SQLite 的 ALTER / CREATE /
/// PRAGMA user_version 都是事务性的):中途失败整体回滚,不会留下"列已加、版本未 bump"
/// 的半截状态导致下次启动 duplicate column。
fn run_versioned_step(
    conn: &Connection,
    version: u32,
    f: impl FnOnce(&Connection) -> Result<(), AppError>,
) -> Result<(), AppError> {
    let tx = crate::storage::db::begin_write(conn)?;
    f(&tx)?;
    set_user_version(&tx, version)?;
    tx.commit()?;
    Ok(())
}

/// 列是否已存在(用 pragma table_info,避免依赖 prepare 失败的副作用)。
fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, AppError> {
    let mut stmt = conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?;
    Ok(stmt.exists(rusqlite::params![table, column])?)
}

/// 缺列才 ALTER ADD。≤2.0.5 的迁移不在事务里,多列步骤可能只加了前几列就中断,
/// 所以每一列都要单独判断,不能只看第一列。table / column / decl 均为内部常量。
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> Result<(), AppError> {
    if !has_column(conn, table, column)? {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
    }
    Ok(())
}

/// 不 bump 版本的纯新增表,每次启动幂等补齐(见 CURRENT_SCHEMA_VERSION 注释)。
///
/// **不要**给新增表 bump user_version:2.0.5 及更早版本看到更高的 user_version 会拒绝
/// 启动,而空的新表对旧版本完全无害。所以这里只做 `CREATE TABLE IF NOT EXISTS`。
fn ensure_additive_tables(conn: &Connection) -> Result<(), AppError> {
    crate::storage::pricing::create_price_records_table(conn)?;
    // Agent Gateway 的 Task / Session 持久化(第二阶段)。与 Model Gateway 的 session
    // 缓存完全独立,旧版本读到这两张空表不会有任何行为变化。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_sessions (
            session_id TEXT PRIMARY KEY,
            agent TEXT NOT NULL,
            provider_session_id TEXT,
            cwd TEXT NOT NULL,
            mode TEXT NOT NULL,
            active_task_id TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS agent_tasks (
            task_id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
            provider_turn_id TEXT,
            status TEXT NOT NULL,
            prompt TEXT NOT NULL,
            final_answer TEXT,
            error_json TEXT,
            events_json TEXT NOT NULL DEFAULT '[]',
            cancel_requested INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            completed_at TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_agent_tasks_session
            ON agent_tasks(session_id, created_at);
         CREATE INDEX IF NOT EXISTS idx_agent_tasks_status
            ON agent_tasks(status);

         -- Session Host 的派生索引。原生会话正文仍在各 Agent 自己的存储里。
         -- 旧版本看到这些空表没有行为变化，所以不提高 user_version。
         CREATE TABLE IF NOT EXISTS session_host_device (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            device_id TEXT NOT NULL,
            created_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS session_host_sessions (
            device_id TEXT NOT NULL,
            agent TEXT NOT NULL,
            native_session_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            title TEXT NOT NULL,
            title_source TEXT NOT NULL,
            project TEXT NOT NULL,
            cwd TEXT NOT NULL,
            created_at TEXT,
            updated_at TEXT,
            last_message_summary TEXT,
            locator_json TEXT NOT NULL,
            read_status TEXT NOT NULL,
            source_availability TEXT NOT NULL,
            last_scan_at TEXT,
            last_error TEXT,
            native_history_status TEXT NOT NULL,
            native_status_source TEXT NOT NULL,
            runtime_status TEXT NOT NULL,
            runtime_verified INTEGER NOT NULL,
            capabilities_json TEXT NOT NULL,
            native_json TEXT NOT NULL,
            inode TEXT,
            file_size INTEGER,
            mtime_ns INTEGER,
            byte_offset INTEGER NOT NULL DEFAULT 0,
            tail_held INTEGER NOT NULL DEFAULT 0,
            schema_version TEXT,
            bad_line_count INTEGER NOT NULL DEFAULT 0,
            message_count INTEGER NOT NULL DEFAULT 0,
            conflict INTEGER NOT NULL DEFAULT 0,
            history_origin TEXT,
            PRIMARY KEY (device_id, agent, native_session_id, namespace)
         );
         CREATE INDEX IF NOT EXISTS idx_session_host_updated
            ON session_host_sessions(updated_at, agent, native_session_id);
         CREATE INDEX IF NOT EXISTS idx_session_host_project
            ON session_host_sessions(project, agent);
         CREATE TABLE IF NOT EXISTS session_host_messages (
            device_id TEXT NOT NULL,
            agent TEXT NOT NULL,
            native_session_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            seq INTEGER NOT NULL,
            native_message_id TEXT NOT NULL,
            role TEXT NOT NULL,
            kind TEXT NOT NULL,
            created_at TEXT,
            byte_offset INTEGER,
            byte_len INTEGER,
            tool_name TEXT,
            PRIMARY KEY (device_id, agent, native_session_id, namespace, seq)
         );
         CREATE TABLE IF NOT EXISTS session_host_conflicts (
            id INTEGER PRIMARY KEY,
            device_id TEXT NOT NULL,
            agent TEXT NOT NULL,
            native_session_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            existing_locator_json TEXT NOT NULL,
            incoming_locator_json TEXT NOT NULL,
            reason TEXT NOT NULL,
            created_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS session_host_sources (
            source_key TEXT PRIMARY KEY,
            agent TEXT NOT NULL,
            availability TEXT NOT NULL,
            last_error TEXT,
            last_scan_at TEXT,
            path TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS session_host_scan (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            status TEXT NOT NULL,
            started_at TEXT,
            finished_at TEXT,
            previous_status TEXT,
            error_summary TEXT,
            sessions_seen INTEGER NOT NULL DEFAULT 0
         );",
    )?;
    // Session Host 的操作台账：应用重启后仍能说清每条命令有没有结果。
    conn.execute_batch(crate::session_host::OPERATIONS_DDL)?;
    // 会话索引可以随时从原始文件重建。旧版本把 Codex 的环境信息当成了标题,删掉这些行,
    // 下次扫描会重新读出用户真正说的第一句。
    const INJECTED_TITLE: &str = "agent = 'codex' AND source_availability = 'available'
        AND (title LIKE '<environment_context>%' OR title LIKE '<user_instructions>%'
             OR title LIKE '# AGENTS.md instructions for %' OR title LIKE '<turn_aborted>%')";
    conn.execute_batch(&format!(
        "DELETE FROM session_host_messages WHERE agent = 'codex' AND native_session_id IN
            (SELECT native_session_id FROM session_host_sessions WHERE {INJECTED_TITLE});
         DELETE FROM session_host_sessions WHERE {INJECTED_TITLE};"
    ))?;
    // 宠物主动调用模型的开关。旧行为空,读取时按原来的行为(开)处理。
    add_column_if_missing(conn, "pet_settings", "proactive_enabled", "INTEGER")?;
    // Agent 任务的真正开始时间和时限。旧行为空，表示没有记录。
    add_column_if_missing(conn, "agent_tasks", "started_at", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "timeout_secs", "INTEGER")?;
    // Agent Gateway R0：任务身份、调用来源、幂等键、身份证据（全部 nullable / 默认值）。
    add_column_if_missing(conn, "agent_tasks", "run_id", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "request_id", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "profile_id", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "model", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "provider", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "reasoning_effort", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "caller", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "caller_depth", "INTEGER")?;
    add_column_if_missing(conn, "agent_tasks", "identity_json", "TEXT")?;
    // R0：Session 的安装实例 / Adapter / Profile 身份映射。
    add_column_if_missing(conn, "agent_sessions", "installation_id", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "adapter_id", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "profile_id", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "model", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "provider", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "reasoning_effort", "TEXT")?;
    // R0：持久化事件、幂等请求、Registry 信任/启停状态、发现缓存（纯新增表，不 bump 版本）。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_events (
            event_id TEXT PRIMARY KEY,
            task_id TEXT NOT NULL REFERENCES agent_tasks(task_id) ON DELETE CASCADE,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL DEFAULT '',
            seq INTEGER NOT NULL,
            ts TEXT NOT NULL,
            kind TEXT NOT NULL,
            payload_json TEXT NOT NULL DEFAULT '{}',
            source TEXT NOT NULL DEFAULT 'normalized',
            truncated INTEGER NOT NULL DEFAULT 0,
            UNIQUE(task_id, seq)
         );
         CREATE INDEX IF NOT EXISTS idx_agent_events_task_seq
            ON agent_events(task_id, seq);
         CREATE TABLE IF NOT EXISTS agent_requests (
            request_id TEXT PRIMARY KEY,
            task_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            created_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS agent_registry_state (
            agent_id TEXT PRIMARY KEY,
            enabled INTEGER NOT NULL DEFAULT 1,
            trusted_sha256 TEXT,
            trusted_at TEXT,
            updated_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS agent_discovery_cache (
            agent_id TEXT PRIMARY KEY,
            status TEXT NOT NULL,
            path TEXT,
            realpath TEXT,
            version TEXT,
            source TEXT,
            error TEXT,
            probed_at TEXT NOT NULL
         );",
    )?;
    add_column_if_missing(conn, "agent_discovery_cache", "executable_sha256", "TEXT")?;
    // Agent Gateway R1：权限 / 任务树 / 工作区 / 预算 / Diff（全部 nullable 或默认值，不 bump 版本）。
    add_column_if_missing(conn, "agent_tasks", "permission", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "root_task_id", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "parent_task_id", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "delegation_depth", "INTEGER")?;
    add_column_if_missing(conn, "agent_tasks", "workspace_id", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "workspace_mode", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "worktree_path", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "worktree_branch", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "base_commit", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "base_tree", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "budget_json", "TEXT")?;
    add_column_if_missing(conn, "agent_tasks", "changes_json", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "workspace_id", "TEXT")?;
    add_column_if_missing(conn, "agent_sessions", "workspace_mode", "TEXT")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_approvals (
            approval_id TEXT PRIMARY KEY,
            root_task_id TEXT NOT NULL,
            parent_task_id TEXT,
            task_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL DEFAULT '',
            agent_id TEXT NOT NULL,
            caller_id TEXT,
            workspace_id TEXT,
            operation TEXT NOT NULL,
            requested_scope TEXT NOT NULL DEFAULT '',
            file_targets_json TEXT NOT NULL DEFAULT '[]',
            command_summary TEXT,
            description TEXT NOT NULL DEFAULT '',
            risk_level TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            status TEXT NOT NULL,
            decision TEXT,
            decided_by TEXT,
            decided_at TEXT,
            updated_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_agent_approvals_task
            ON agent_approvals(task_id);
         CREATE INDEX IF NOT EXISTS idx_agent_approvals_status
            ON agent_approvals(status);
         CREATE TABLE IF NOT EXISTS agent_controls (
            control_id TEXT PRIMARY KEY,
            task_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            mode TEXT NOT NULL,
            status TEXT NOT NULL,
            prompt TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_agent_controls_task
            ON agent_controls(task_id);
         CREATE INDEX IF NOT EXISTS idx_agent_controls_session
            ON agent_controls(session_id, created_at);
         CREATE TABLE IF NOT EXISTS agent_workspace_leases (
            lease_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            canonical_path TEXT NOT NULL,
            mode TEXT NOT NULL,
            owner_task_id TEXT NOT NULL,
            root_task_id TEXT,
            worktree_path TEXT,
            branch TEXT,
            created_at TEXT NOT NULL,
            renewed_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            state TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_agent_leases_workspace
            ON agent_workspace_leases(workspace_id, state);",
    )?;
    // Cleanup Center 的增量表（additive，不改既有表 / 不 bump user_version）。
    conn.execute_batch(CLEANUP_CENTER_DDL)?;
    // R3–Final 追加列：隔离区占用与通用文件计划历史（旧行取默认值）。
    add_column_if_missing(
        conn,
        "cleanup_history",
        "quarantined_bytes",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(
        conn,
        "cleanup_history_items",
        "quarantined_bytes",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(conn, "cleanup_history_items", "action", "TEXT")?;
    add_column_if_missing(conn, "cleanup_history_items", "source", "TEXT")?;
    Ok(())
}

/// Cleanup Center 私有表。只保存设置、保护规则与操作历史元数据；
/// 不存文件内容、凭据或 .env 原文。
pub(crate) const CLEANUP_CENTER_DDL: &str = "
CREATE TABLE IF NOT EXISTS cleanup_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cleanup_protections (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    value TEXT NOT NULL,
    note TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(kind, value)
);
CREATE TABLE IF NOT EXISTS cleanup_history (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    items_total INTEGER NOT NULL,
    items_completed INTEGER NOT NULL,
    items_skipped INTEGER NOT NULL,
    items_failed INTEGER NOT NULL,
    freed_bytes INTEGER NOT NULL,
    quarantined_bytes INTEGER NOT NULL DEFAULT 0,
    skipped_bytes INTEGER NOT NULL,
    failed_bytes INTEGER NOT NULL,
    observed_volume_delta_bytes INTEGER,
    hardlink_shared_bytes INTEGER NOT NULL DEFAULT 0,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    summary TEXT
);
CREATE INDEX IF NOT EXISTS idx_cleanup_history_time ON cleanup_history(started_at DESC);
CREATE TABLE IF NOT EXISTS cleanup_scan_snapshots (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    saved_at TEXT NOT NULL,
    scanner_version TEXT NOT NULL,
    rules_fp TEXT NOT NULL,
    roots_json TEXT NOT NULL,
    scan_id TEXT NOT NULL,
    snapshot_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cleanup_history_items (
    history_id TEXT NOT NULL REFERENCES cleanup_history(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    candidate_id TEXT NOT NULL,
    project_name TEXT NOT NULL,
    profile_label TEXT NOT NULL,
    path TEXT NOT NULL,
    status TEXT NOT NULL,
    freed_bytes INTEGER NOT NULL DEFAULT 0,
    planned_bytes INTEGER NOT NULL DEFAULT 0,
    files_deleted INTEGER NOT NULL DEFAULT 0,
    quarantined_bytes INTEGER NOT NULL DEFAULT 0,
    action TEXT,
    source TEXT,
    reason_code TEXT,
    reason TEXT,
    PRIMARY KEY (history_id, seq)
);
CREATE TABLE IF NOT EXISTS cleanup_quarantine (
    entry_id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    source TEXT NOT NULL,
    title TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT '',
    rule_id TEXT NOT NULL DEFAULT '',
    risk TEXT NOT NULL DEFAULT 'medium',
    reason TEXT NOT NULL DEFAULT '',
    original_path TEXT NOT NULL,
    quarantine_path TEXT NOT NULL,
    dev INTEGER NOT NULL,
    ino INTEGER NOT NULL,
    bytes INTEGER NOT NULL DEFAULT 0,
    logical_bytes INTEGER NOT NULL DEFAULT 0,
    files INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    error TEXT,
    created_at TEXT NOT NULL,
    restored_at TEXT,
    purged_at TEXT,
    lossy INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_cleanup_quarantine_state ON cleanup_quarantine(state, created_at);
";

/// 不 bump 版本的纯新增列,每次启动幂等补齐(见 CURRENT_SCHEMA_VERSION 注释)。
fn ensure_additive_columns(conn: &Connection) -> Result<(), AppError> {
    // 缓存 token 单价(nullable)。NULL 时按 Anthropic 口径默认倍率推算
    // (读 = input×0.1,写 = input×1.25),见 pricing::ModelPrice。
    // 2.0.5 读 model_pricing 用显式列名,多出这两列不影响降级后打开。
    add_column_if_missing(conn, "model_pricing", "cache_read_price", "REAL")?;
    add_column_if_missing(conn, "model_pricing", "cache_write_price", "REAL")?;
    // 一条逻辑请求可能经过多次上游尝试,每次尝试一行,同一个 request_id。
    // 旧行这些列为 NULL,查询按写入顺序推断最后一次尝试,不回填。
    // cost_basis 是计价依据(JSON,见 pricing::CostBasis),NULL = 升级前的成本,没留依据。
    for (column, kind) in [
        ("attempt_index", "INTEGER"),
        ("attempt_latency_ms", "INTEGER"),
        ("provider_id", "TEXT"),
        ("error_code", "TEXT"),
        ("parent_request_id", "TEXT"),
        ("cost_basis", "TEXT"),
        // 输入 token 是否不含缓存(1 = 不含,Anthropic 口径),补算费用要用。NULL = 旧记录,不知道。
        ("input_excludes_cache", "INTEGER"),
    ] {
        add_column_if_missing(conn, "request_logs", column, kind)?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_request_logs_request_id
            ON request_logs(request_id, attempt_index);
         CREATE INDEX IF NOT EXISTS idx_request_logs_parent
            ON request_logs(parent_request_id) WHERE parent_request_id IS NOT NULL;
         -- 线路状态在网关繁忙时会频繁刷新,每一项都必须能直接定位到最近一行。
         CREATE INDEX IF NOT EXISTS idx_request_logs_profile_time
            ON request_logs(route_profile_id, timestamp) WHERE route_profile_id != '';
         CREATE INDEX IF NOT EXISTS idx_request_logs_profile_failed
            ON request_logs(route_profile_id, timestamp) WHERE status_code >= 400;
         CREATE INDEX IF NOT EXISTS idx_request_logs_profile_switched
            ON request_logs(route_profile_id, timestamp) WHERE attempt_index > 1;
         CREATE INDEX IF NOT EXISTS idx_request_logs_provider_id_time
            ON request_logs(provider_id, timestamp) WHERE provider_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_request_logs_provider_id_failed
            ON request_logs(provider_id, timestamp)
            WHERE provider_id IS NOT NULL AND status_code >= 400;
         CREATE INDEX IF NOT EXISTS idx_request_logs_provider_time
            ON request_logs(provider, timestamp);
         CREATE INDEX IF NOT EXISTS idx_request_logs_provider_failed
            ON request_logs(provider, timestamp) WHERE status_code >= 400;",
    )?;
    // 套用模板后线路的版本,撤销前用来判断之后是否又被改过。
    add_column_if_missing(conn, "route_template_snapshots", "applied_version", "TEXT")?;
    // 最近一次测试连接的时间与错误码。旧版本只写 status,不认识这两列也不受影响。
    add_column_if_missing(conn, "providers", "last_verified_at", "TEXT")?;
    add_column_if_missing(conn, "providers", "last_verify_error_code", "TEXT")?;
    // 会话日志里已经对上网关记录的条目,再次同步时跳过。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_log_matches (
            source TEXT NOT NULL,
            external_id TEXT NOT NULL,
            PRIMARY KEY (source, external_id)
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// DeepSeek 已下线的模型 ID。`deepseek-v4-flash` 改名为 `deepseek-flash`,
/// `deepseek-v4-flash-vision-exp` 的视觉并入 `deepseek-flash`。
const DEEPSEEK_RETIRED_FLASH: [&str; 2] = ["deepseek-v4-flash", "deepseek-v4-flash-vision-exp"];
const DEEPSEEK_FLASH: &str = "deepseek-flash";

fn to_json(v: &impl serde::Serialize) -> Result<String, AppError> {
    serde_json::to_string(v).map_err(|e| AppError::internal(e.to_string()))
}

/// 官方 DeepSeek 端点原生支持 Responses API（deepseek-flash / deepseek-v4-pro）。
/// 给存量 DeepSeek provider 补齐 responses_base_url 与 openai_responses 协议；
/// 只处理官方 base_url，自定义代理不注入官方端点（避免绕过代理直连）。
const DEEPSEEK_NATIVE_RESPONSES_MIGRATION_KEY: &str = "migration.deepseek_native_responses.v1";

fn enable_deepseek_native_responses(conn: &Connection) -> Result<(), AppError> {
    if crate::storage::app_settings::get(conn, DEEPSEEK_NATIVE_RESPONSES_MIGRATION_KEY)?.as_deref()
        == Some("1")
    {
        return Ok(());
    }
    type Row = (String, String, Option<String>, String);
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT id, base_url, responses_base_url, protocol
             FROM providers WHERE provider_type = 'deepseek'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;

    for (id, base_url, responses_base_url, protocol) in rows {
        let is_official = base_url.trim().trim_end_matches('/')
            == crate::storage::generated_provider_catalog::DEEPSEEK_BASE_URL;
        if !is_official {
            continue;
        }
        let mut protocols: Vec<String> =
            serde_json::from_str(&protocol).unwrap_or_else(|_| vec![protocol.clone()]);
        let has_responses_proto = protocols.iter().any(|p| p == "openai_responses");
        let needs_responses_url = responses_base_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty());
        if has_responses_proto && !needs_responses_url {
            continue;
        }
        if !has_responses_proto {
            protocols.push("openai_responses".to_string());
        }
        let protocol_json = to_json(&protocols)?;
        let responses_url = if needs_responses_url {
            Some(crate::storage::generated_provider_catalog::DEEPSEEK_RESPONSES_URL.to_string())
        } else {
            responses_base_url
        };
        conn.execute(
            "UPDATE providers SET responses_base_url = ?1, protocol = ?2 WHERE id = ?3",
            rusqlite::params![responses_url, protocol_json, &id],
        )?;
    }
    // 一次性标记：用户之后手动关闭 Responses / 清空端点时，启动不再覆盖。
    crate::storage::app_settings::set(conn, DEEPSEEK_NATIVE_RESPONSES_MIGRATION_KEY, "1")?;
    Ok(())
}

/// 把存量 DeepSeek provider 里对旧 flash ID 的引用改成 `deepseek-flash`,并给它补 vision 能力。
/// 只处理仍引用旧 ID 的 provider,处理完引用即消失,之后启动不会再改用户手动编辑。
/// 不 bump 版本:纯数据修正,降级后旧版也能读。
fn rename_retired_deepseek_models(conn: &Connection) -> Result<(), AppError> {
    type Row = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT id, default_model, reasoning_model, supported_models, model_capabilities, model_mapping
             FROM providers WHERE provider_type = 'deepseek'",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?
        .collect::<Result<_, _>>()?;

    let is_retired = |m: &str| DEEPSEEK_RETIRED_FLASH.contains(&m);

    for (id, default_model, reasoning_model, supported, caps, mapping) in rows {
        // 两个旧 ID 都以 deepseek-v4-flash 开头,子串命中即可能引用。
        let mentions = |v: &Option<String>| {
            v.as_deref()
                .is_some_and(|s| s.contains(DEEPSEEK_RETIRED_FLASH[0]))
        };
        let route_overrides: i64 = conn.query_row(
            "SELECT COUNT(*) FROM route_profile_providers
             WHERE provider_id = ?1 AND model_override IN (?2, ?3)",
            rusqlite::params![&id, DEEPSEEK_RETIRED_FLASH[0], DEEPSEEK_RETIRED_FLASH[1]],
            |r| r.get(0),
        )?;
        if !is_retired(&default_model)
            && ![&reasoning_model, &supported, &caps, &mapping]
                .into_iter()
                .any(mentions)
            && route_overrides == 0
        {
            continue;
        }

        let swap = |m: String| {
            if is_retired(&m) {
                DEEPSEEK_FLASH.to_string()
            } else {
                m
            }
        };
        let default_model = swap(default_model);
        let reasoning_model = reasoning_model.map(swap);

        let supported = match supported
            .as_deref()
            .map(serde_json::from_str::<Vec<String>>)
        {
            Some(Ok(list)) => {
                let mut out: Vec<String> = Vec::new();
                for m in list.into_iter().map(swap) {
                    if !out.contains(&m) {
                        out.push(m);
                    }
                }
                Some(to_json(&out)?)
            }
            _ => supported,
        };

        let caps = match caps
            .as_deref()
            .map(serde_json::from_str::<std::collections::BTreeMap<String, Vec<String>>>)
        {
            Some(Ok(mut map)) => {
                let retired: Vec<Vec<String>> = DEEPSEEK_RETIRED_FLASH
                    .iter()
                    .filter_map(|m| map.remove(*m))
                    .collect();
                if !retired.is_empty() {
                    let flash = map.entry(DEEPSEEK_FLASH.to_string()).or_default();
                    let vision = crate::providers::capabilities::CAP_VISION.to_string();
                    for cap in retired.into_iter().flatten().chain([vision]) {
                        if !flash.contains(&cap) {
                            flash.push(cap);
                        }
                    }
                }
                Some(to_json(&map)?)
            }
            _ => caps,
        };

        let mapping = match mapping
            .as_deref()
            .map(serde_json::from_str::<serde_json::Map<String, serde_json::Value>>)
        {
            Some(Ok(mut map)) => {
                for v in map.values_mut() {
                    if v.as_str().is_some_and(is_retired) {
                        *v = DEEPSEEK_FLASH.into();
                    }
                }
                Some(to_json(&map)?)
            }
            _ => mapping,
        };

        conn.execute(
            "UPDATE providers SET default_model = ?1, reasoning_model = ?2, supported_models = ?3,
                model_capabilities = ?4, model_mapping = ?5 WHERE id = ?6",
            rusqlite::params![default_model, reasoning_model, supported, caps, mapping, id],
        )?;
        conn.execute(
            "UPDATE route_profile_providers SET model_override = ?1
             WHERE provider_id = ?2 AND model_override IN (?3, ?4)",
            rusqlite::params![
                DEEPSEEK_FLASH,
                &id,
                DEEPSEEK_RETIRED_FLASH[0],
                DEEPSEEK_RETIRED_FLASH[1]
            ],
        )?;
    }
    Ok(())
}

/// 新迁移按 version 分支。
fn run_versioned_migrations(conn: &Connection, from_version: u32) -> Result<(), AppError> {
    if from_version < 2 {
        run_versioned_step(conn, 2, |conn| {
            // v2:Codex remote compaction v2 本地实现的两个开关字段。
            // 默认 enabled=1(开)+ summary_max_tokens=1500。
            // legacy_baseline_v1 已经创了 gateway_settings 表,这里只加列。
            // 逐列幂等:兼容旧实现两条 ALTER 之间失败留下的半截 schema。
            if !has_column(conn, "gateway_settings", "codex_compact_enabled")? {
                conn.execute_batch(
                "ALTER TABLE gateway_settings ADD COLUMN codex_compact_enabled INTEGER NOT NULL DEFAULT 1;",
            )?;
            }
            if !has_column(conn, "gateway_settings", "codex_compact_summary_max_tokens")? {
                conn.execute_batch(
                "ALTER TABLE gateway_settings ADD COLUMN codex_compact_summary_max_tokens INTEGER NOT NULL DEFAULT 1500;",
            )?;
            }
            Ok(())
        })?;
    }
    if from_version < 3 {
        run_versioned_step(conn, 3, |conn| {
            // v3:per-model 上下文窗口覆盖({model_id → window_tokens} JSON)。
            // 用户在 UI 覆盖 catalog 内置窗口;auto_compact 据此算自压缩阈值。
            if !has_column(conn, "providers", "model_context_windows")? {
                conn.execute_batch("ALTER TABLE providers ADD COLUMN model_context_windows TEXT;")?;
            }
            Ok(())
        })?;
    }
    if from_version < 4 {
        run_versioned_step(conn, 4, |conn| {
            // v4:(source, timestamp) 复合索引。Dashboard 的"按策略成本"等查询带
            // `WHERE source='gateway' AND timestamp >= ?`,此前只有单列 timestamp 索引,
            // 时间区间内所有 source 的行(含数万条 session 用量)都要回表过滤 source。
            // 复合索引让 gateway 行的时间区间被直接定位,大库冷缓存首屏明显变快。
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_source_timestamp
                ON request_logs(source, timestamp);",
            )?;
            Ok(())
        })?;
    }
    if from_version < 5 {
        run_versioned_step(conn, 5, |conn| {
            // v5:lifetime 统计的覆盖索引。get_stats / get_runtime_kpis 每 5s 对全表
            // SUM(tokens/cost/cache),而 request_logs 行含数 KB 的 trace_json,全表扫
            // 等于读整个库文件(实测 306MB 库:74ms 热缓存,冷缓存秒级)。覆盖索引把
            // 聚合需要的窄列单独存一份(~3MB),实测同查询降到 15ms 且冷缓存不再读大行。
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_stats
                ON request_logs(source, timestamp, status_code, latency_ms,
                                input_tokens, output_tokens, cost,
                                cache_write_tokens, cache_read_tokens);",
            )?;
            Ok(())
        })?;
    }
    if from_version < 6 {
        run_versioned_step(conn, 6, |conn| {
            // v6:今日花费预警的开关 + 阈值。带幂等守卫——之前这两列错误地塞在
            // legacy_baseline_v1 里(只对全新 DB 跑),已 current>=1 的存量用户漏列、
            // 升级后 get() 崩;此处补回。守卫还能兼容"曾被手动加过列"的 DB,避免
            // 重复 ALTER 报错。
            add_column_if_missing(
                conn,
                "gateway_settings",
                "cost_alert_enabled",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            add_column_if_missing(conn, "gateway_settings", "cost_alert_threshold", "REAL")?;
            Ok(())
        })?;
    }
    if from_version < 7 {
        run_versioned_step(conn, 7, |conn| {
            add_column_if_missing(
                conn,
                "gateway_settings",
                "request_body_limit_mb",
                "INTEGER NOT NULL DEFAULT 32",
            )?;
            Ok(())
        })?;
    }
    if from_version < 8 {
        run_versioned_step(conn, 8, |conn| {
            for (column, decl) in [
                ("wake_enabled", "INTEGER NOT NULL DEFAULT 1"),
                ("wake_request_control", "INTEGER NOT NULL DEFAULT 0"),
                ("wake_cooldown_seconds", "INTEGER NOT NULL DEFAULT 900"),
                ("wake_keep_display_awake", "INTEGER NOT NULL DEFAULT 0"),
            ] {
                add_column_if_missing(conn, "gateway_settings", column, decl)?;
            }
            Ok(())
        })?;
    }
    if from_version < 9 {
        run_versioned_step(conn, 9, |conn| {
            // v9: daily spend hard gate (block / force_cheapest). Separate from cost_alert
            // (notify-only). Idempotent for DBs that already got manual columns.
            for (column, decl) in [
                ("cost_budget_enabled", "INTEGER NOT NULL DEFAULT 0"),
                ("cost_budget_threshold", "REAL"),
                (
                    "cost_budget_strategy",
                    "TEXT NOT NULL DEFAULT 'notify_only'",
                ),
            ] {
                add_column_if_missing(conn, "gateway_settings", column, decl)?;
            }
            Ok(())
        })?;
    }
    if from_version < 10 {
        run_versioned_step(conn, 10, |conn| {
            // v10: auto-compact user knobs (enabled + context usage %).
            // New databases default OFF: the agent owns context management, the
            // gateway only compacts when explicitly authorized. Legacy DBs that
            // already ran this migration keep their stored value, which may reflect
            // the old default-on; that ambiguity is disclosed in the closeout report
            // rather than silently rewriting an explicit user choice.
            add_column_if_missing(
                conn,
                "gateway_settings",
                "auto_compact_enabled",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            add_column_if_missing(
                conn,
                "gateway_settings",
                "auto_compact_usage_percent",
                "INTEGER NOT NULL DEFAULT 85",
            )?;
            Ok(())
        })?;
    }
    if from_version < 11 {
        run_versioned_step(conn, 11, |conn| {
            // v11: outbound HTTP proxy + request_logs columns used by hot-path queries.
            add_column_if_missing(
                conn,
                "gateway_settings",
                "outbound_proxy_enabled",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            add_column_if_missing(conn, "gateway_settings", "outbound_proxy_url", "TEXT")?;
            add_column_if_missing(conn, "request_logs", "route_profile_id", "TEXT")?;
            conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_session_id
                ON request_logs(session_id)
                WHERE session_id IS NOT NULL AND session_id != '';
             CREATE INDEX IF NOT EXISTS idx_request_logs_route_profile_id
                ON request_logs(route_profile_id)
                WHERE route_profile_id IS NOT NULL AND route_profile_id != '';
             UPDATE request_logs
                SET route_profile_id = json_extract(trace_json, '$.route_decision.profile_id')
              WHERE (route_profile_id IS NULL OR route_profile_id = '')
                AND trace_json IS NOT NULL
                AND json_valid(trace_json);",
            )?;
            Ok(())
        })?;
    }
    if from_version < 12 {
        run_versioned_step(conn, 12, |conn| {
            // v12: 路由模板回滚快照。每条 route profile 最多保留一份「套用模板前」的成员。
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS route_template_snapshots (
                route_profile_id TEXT PRIMARY KEY,
                template_id TEXT NOT NULL,
                snapshot_json TEXT NOT NULL,
                applied_at TEXT NOT NULL
             );",
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

/// 1.3.6 及更早版本累计下来的所有 schema 操作。**所有语句必须 idempotent**
/// (`CREATE IF NOT EXISTS` / `is_ok` 守卫 / 等价手段),因为已有用户首次升级
/// 会跑这里一次,跑完才会 set user_version=1。
fn legacy_baseline_v1(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS providers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            provider_type TEXT NOT NULL,
            base_url TEXT NOT NULL,
            api_key TEXT,
            default_model TEXT NOT NULL,
            reasoning_model TEXT,
            protocol TEXT NOT NULL,
            timeout_seconds INTEGER NOT NULL DEFAULT 120,
            status TEXT NOT NULL DEFAULT 'not_tested',
            enabled INTEGER NOT NULL DEFAULT 1,
            is_active INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS gateway_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            host TEXT NOT NULL DEFAULT '127.0.0.1',
            port INTEGER NOT NULL DEFAULT 9090,
            active_provider_id TEXT,
            input_protocol TEXT NOT NULL DEFAULT 'openai_responses',
            output_protocol TEXT NOT NULL DEFAULT 'openai_chat_completions',
            auto_start INTEGER NOT NULL DEFAULT 0,
            log_retention_days INTEGER NOT NULL DEFAULT 14,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS request_logs (
            id TEXT PRIMARY KEY,
            request_id TEXT NOT NULL,
            timestamp TEXT NOT NULL,
            client TEXT,
            provider TEXT,
            model TEXT,
            route TEXT,
            status_code INTEGER,
            latency_ms INTEGER,
            input_tokens INTEGER,
            output_tokens INTEGER,
            raw_request TEXT,
            converted_request TEXT,
            raw_response TEXT,
            converted_response TEXT,
            sse_events TEXT,
            tool_calls TEXT,
            error_message TEXT
        );

        CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        ",
    )?;

    // Phase 6: route profiles tables
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS route_profiles (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            client_type TEXT NOT NULL,
            input_protocol TEXT NOT NULL,
            mode TEXT NOT NULL DEFAULT 'manual',
            active_provider_id TEXT,
            enabled INTEGER NOT NULL DEFAULT 1,
            is_default INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS route_profile_providers (
            id TEXT PRIMARY KEY,
            route_profile_id TEXT NOT NULL,
            provider_id TEXT NOT NULL,
            priority INTEGER NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            model_override TEXT,
            max_retries INTEGER NOT NULL DEFAULT 0,
            cooldown_seconds INTEGER NOT NULL DEFAULT 600,
            failover_on_status_codes TEXT,
            failover_on_error_keywords TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS provider_runtime_status (
            provider_id TEXT PRIMARY KEY,
            available INTEGER NOT NULL DEFAULT 1,
            consecutive_failures INTEGER NOT NULL DEFAULT 0,
            last_error TEXT,
            last_error_code TEXT,
            last_error_at TEXT,
            cooldown_until TEXT,
            quota_exhausted INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );
        ",
    )?;

    // Migration: add supported_models column to providers
    let has_sm: bool = conn
        .prepare("SELECT supported_models FROM providers LIMIT 0")
        .is_ok();
    if !has_sm {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN supported_models TEXT;")?;
    }

    // Migration: add model_mapping column to providers
    let has_mm: bool = conn
        .prepare("SELECT model_mapping FROM providers LIMIT 0")
        .is_ok();
    if !has_mm {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN model_mapping TEXT;")?;
    }

    // Migration: add extra_headers column to providers
    let has_eh: bool = conn
        .prepare("SELECT extra_headers FROM providers LIMIT 0")
        .is_ok();
    if !has_eh {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN extra_headers TEXT;")?;
    }

    // Migration: add anthropic_base_url column to providers
    let has_abu: bool = conn
        .prepare("SELECT anthropic_base_url FROM providers LIMIT 0")
        .is_ok();
    if !has_abu {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN anthropic_base_url TEXT;")?;
    }

    // Migration: add supports_vision column to providers
    let has_sv: bool = conn
        .prepare("SELECT supports_vision FROM providers LIMIT 0")
        .is_ok();
    if !has_sv {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN supports_vision INTEGER;")?;
    }

    // Migration: add responses_base_url column to providers
    let has_rbu: bool = conn
        .prepare("SELECT responses_base_url FROM providers LIMIT 0")
        .is_ok();
    if !has_rbu {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN responses_base_url TEXT;")?;
    }

    // Phase 7b: model_pricing table
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_pricing (
            id TEXT PRIMARY KEY,
            provider TEXT NOT NULL,
            model_pattern TEXT NOT NULL,
            input_price REAL NOT NULL,
            output_price REAL NOT NULL,
            is_custom INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        )",
    )?;
    // Populate defaults
    crate::storage::pricing::ensure_defaults(conn)?;

    // Migration: add cost column to request_logs
    let has_cost: bool = conn
        .prepare("SELECT cost FROM request_logs LIMIT 0")
        .is_ok();
    if !has_cost {
        conn.execute_batch("ALTER TABLE request_logs ADD COLUMN cost REAL;")?;
    }
    // Migration: add auto_cache_control and supports_cache columns
    let has_acc: bool = conn
        .prepare("SELECT auto_cache_control FROM providers LIMIT 0")
        .is_ok();
    if !has_acc {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN auto_cache_control INTEGER;")?;
    }
    let has_sc: bool = conn
        .prepare("SELECT supports_cache FROM providers LIMIT 0")
        .is_ok();
    if !has_sc {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN supports_cache INTEGER;")?;
    }

    // Migration: route_profiles.selection_strategy —— failover 候选排序策略。
    // 'priority'（默认，手工顺序）/ 'cheapest'（单价升序）/ 'fastest'（近期延迟升序）。
    // 默认 'priority' 保证旧路由行为不变。
    let has_sel_strategy: bool = conn
        .prepare("SELECT selection_strategy FROM route_profiles LIMIT 0")
        .is_ok();
    if !has_sel_strategy {
        conn.execute_batch(
            "ALTER TABLE route_profiles ADD COLUMN selection_strategy TEXT NOT NULL DEFAULT 'priority';",
        )?;
    }

    // Migration: provider_runtime_status 加主动健康探测列。
    // 这些列只反映后台探测结果，仅用于展示，绝不参与路由（available/cooldown 才参与）。
    // 逐列判断:旧版不在事务里跑,四列可能只加了一部分。
    for (column, decl) in [
        ("last_probe_ok", "INTEGER"),
        ("last_probe_at", "TEXT"),
        ("last_probe_latency_ms", "INTEGER"),
        ("last_probe_error", "TEXT"),
    ] {
        add_column_if_missing(conn, "provider_runtime_status", column, decl)?;
    }

    // Migration: gateway_settings.health_probe_enabled —— 后台健康探测开关，默认关。
    let has_hp: bool = conn
        .prepare("SELECT health_probe_enabled FROM gateway_settings LIMIT 0")
        .is_ok();
    if !has_hp {
        conn.execute_batch(
            "ALTER TABLE gateway_settings ADD COLUMN health_probe_enabled INTEGER NOT NULL DEFAULT 0;",
        )?;
    }

    // 注:gateway_settings 的 cost_alert 列改由 v6 versioned migration 负责
    // (见 run_versioned_migrations)。新列必须走 versioned + bump version,
    // 否则已 current>=1 的存量用户跑不到 baseline、永远漏列(2026-06 踩过)。

    // Migration: add model_capabilities column to providers
    // Stores per-model capability matrix as JSON: {"model_id": ["text","vision","reasoning",...]}
    // Routing layer uses this to pick the right model when request features (image/audio/...)
    // demand a capability the default_model lacks. Supersedes the per-provider supports_vision
    // flag for vision-aware routing while keeping it as a coarse summary.
    let has_mc: bool = conn
        .prepare("SELECT model_capabilities FROM providers LIMIT 0")
        .is_ok();
    if !has_mc {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN model_capabilities TEXT;")?;
    }

    // Migration: add routing_conditions to route_profile_providers
    let has_rc: bool = conn
        .prepare("SELECT routing_conditions FROM route_profile_providers LIMIT 0")
        .is_ok();
    if !has_rc {
        conn.execute_batch(
            "ALTER TABLE route_profile_providers ADD COLUMN routing_conditions TEXT;",
        )?;
    }

    // 历史 cost 回填不在 baseline 里做:此时 source / cache_* 列还没加,回填 SQL 必然
    // 失败且之后不再重试。改由启动后的后台任务在所有列就绪后执行(见 pricing::backfill_costs)。

    // Phase 7: config_backups table
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS config_backups (
            id TEXT PRIMARY KEY,
            tool_type TEXT NOT NULL,
            source_path TEXT NOT NULL,
            backup_path TEXT NOT NULL,
            backup_kind TEXT NOT NULL,
            created_at TEXT NOT NULL,
            metadata_json TEXT
        );
        ",
    )?;

    // Index on request_logs.timestamp for stats query performance
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_request_logs_timestamp ON request_logs(timestamp);",
    )?;

    // Clean up orphan route_profile_providers referencing deleted providers
    conn.execute_batch(
        "DELETE FROM route_profile_providers WHERE provider_id NOT IN (SELECT id FROM providers);",
    )?;

    // Migration: add trace_json column if not present
    let has_trace: bool = conn
        .prepare("SELECT trace_json FROM request_logs LIMIT 0")
        .is_ok();
    if !has_trace {
        conn.execute_batch("ALTER TABLE request_logs ADD COLUMN trace_json TEXT;")?;
    }

    // Migration: provider_quirks (JSON) — per-provider known-bad request fields
    // and reasoning/thinking parameter bounds. Consumed by gateway refiners
    // (body_filter, thinking_rectifier) when their switches are on.
    let has_pq: bool = conn
        .prepare("SELECT provider_quirks FROM providers LIMIT 0")
        .is_ok();
    if !has_pq {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN provider_quirks TEXT;")?;
    }

    // Migration: per-provider refiner switches. NULL = inherit global toggle
    // from gateway_settings, 0 = force off, 1 = force on. Default NULL keeps
    // every existing provider in "transparent" mode until the user opts in.
    for col in [
        "body_filter_enabled",
        "thinking_rectifier_enabled",
        "error_mapper_enabled",
    ] {
        let has: bool = conn
            .prepare(&format!("SELECT {col} FROM providers LIMIT 0"))
            .is_ok();
        if !has {
            conn.execute_batch(&format!("ALTER TABLE providers ADD COLUMN {col} INTEGER;"))?;
        }
    }

    // Migration: model_degradation_chain (JSON map { requested_model → [fallback,...] }).
    // Used by provider_selector when the primary model on a provider fails;
    // the gateway walks the chain before moving to the next failover candidate.
    let has_mdc: bool = conn
        .prepare("SELECT model_degradation_chain FROM providers LIMIT 0")
        .is_ok();
    if !has_mdc {
        conn.execute_batch("ALTER TABLE providers ADD COLUMN model_degradation_chain TEXT;")?;
    }

    // Phase 8: client_apply_history — one row per `apply` / `disable` /
    // `toggle` call against any of the 5 clients (codex / claude_code /
    // opencode / gemini / atomcode). Stores a snapshot of the pre-write
    // on-disk config so the user can roll back from the UI. Retention:
    // first 'initial' row per client kept forever + most recent 10 others.
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS client_apply_history (
            id TEXT PRIMARY KEY,
            client_id TEXT NOT NULL,
            action TEXT NOT NULL,
            snapshot_json TEXT NOT NULL,
            summary TEXT NOT NULL,
            is_initial INTEGER NOT NULL DEFAULT 0,
            agentgate_version TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_client_apply_history_client_created
          ON client_apply_history(client_id, created_at DESC);
        ",
    )?;

    // Migration: global refiner toggles on gateway_settings. Default 0 (off)
    // — per-provider switch can still force on if user opts in explicitly.
    for col in [
        "body_filter_global",
        "thinking_rectifier_global",
        "error_mapper_global",
    ] {
        let has: bool = conn
            .prepare(&format!("SELECT {col} FROM gateway_settings LIMIT 0"))
            .is_ok();
        if !has {
            conn.execute_batch(&format!(
                "ALTER TABLE gateway_settings ADD COLUMN {col} INTEGER NOT NULL DEFAULT 0;"
            ))?;
        }
    }

    // Migration: source / session_id / external_id 三列 —— request_logs 不再
    // 是 gateway 专属，要能同时容纳从客户端本地日志（Claude / Codex / Gemini）
    // 扫出的条目。
    //   - source：'gateway' / 'claude_session' / 'codex_session' / 'gemini_session'
    //     老数据 backfill 成 'gateway'。NOT NULL 但 default 走 SQLite ALTER 限制
    //     （不允许非常量 default），用 backfill UPDATE 补齐。
    //   - session_id：客户端的会话指纹 / session_id；按会话聚合视图用。
    //   - external_id：每条客户端日志的稳定唯一 ID（message_id / event_id），
    //     供 session 同步去重。gateway 路径填请求的 UUID。
    let has_source: bool = conn
        .prepare("SELECT source FROM request_logs LIMIT 0")
        .is_ok();
    if !has_source {
        conn.execute_batch(
            "ALTER TABLE request_logs ADD COLUMN source TEXT;
             UPDATE request_logs SET source = 'gateway' WHERE source IS NULL;",
        )?;
    }
    let has_sid: bool = conn
        .prepare("SELECT session_id FROM request_logs LIMIT 0")
        .is_ok();
    if !has_sid {
        conn.execute_batch("ALTER TABLE request_logs ADD COLUMN session_id TEXT;")?;
    }
    let has_ext: bool = conn
        .prepare("SELECT external_id FROM request_logs LIMIT 0")
        .is_ok();
    if !has_ext {
        conn.execute_batch(
            "ALTER TABLE request_logs ADD COLUMN external_id TEXT;
             CREATE INDEX IF NOT EXISTS idx_request_logs_source_external_id
                ON request_logs(source, external_id)
                WHERE external_id IS NOT NULL;",
        )?;
    }

    // Migration: split cache tokens into Write vs Read so the dashboard can
    // show the real value of session affinity / prompt caching. Upstream
    // formats:
    //   - Anthropic: usage.cache_creation_input_tokens (Write)
    //                usage.cache_read_input_tokens     (Read)
    //   - OpenAI Responses:    input_tokens_details.cached_tokens     (Read)
    //   - OpenAI Chat Completions: prompt_tokens_details.cached_tokens (Read)
    //   - Some Chinese providers: bare `cached_tokens` (Read)
    // OpenAI-family doesn't separately track cache writes; we leave Write as
    // NULL for those rows so the UI can render "—" rather than a misleading 0.
    let has_cwt: bool = conn
        .prepare("SELECT cache_write_tokens FROM request_logs LIMIT 0")
        .is_ok();
    if !has_cwt {
        conn.execute_batch("ALTER TABLE request_logs ADD COLUMN cache_write_tokens INTEGER;")?;
    }
    let has_crt: bool = conn
        .prepare("SELECT cache_read_tokens FROM request_logs LIMIT 0")
        .is_ok();
    if !has_crt {
        conn.execute_batch("ALTER TABLE request_logs ADD COLUMN cache_read_tokens INTEGER;")?;
    }

    // Ensure gateway_settings has exactly one row
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM gateway_settings", [], |row| {
        row.get(0)
    })?;
    if count == 0 {
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO gateway_settings (id, host, port, input_protocol, output_protocol, auto_start, log_retention_days, updated_at)
             VALUES (1, '127.0.0.1', 9090, 'openai_responses', 'openai_chat_completions', 0, 14, ?1)",
            [&now],
        )?;
    }

    // Migration: convert protocol from single string to JSON array
    // e.g. "openai_chat_completions" → '["openai_chat_completions"]'
    conn.execute_batch(
        "UPDATE providers SET protocol = '[\"' || protocol || '\"]' WHERE protocol NOT LIKE '[%';",
    )?;

    // Migration: rename "OpenCode Default" route profile to "Chat Completions Default"
    conn.execute_batch(
        "UPDATE route_profiles SET name = 'Chat Completions Default' WHERE name = 'OpenCode Default' AND input_protocol = 'openai_chat_completions';",
    )?;

    // Seed default providers on first run
    seed_default_providers(conn)?;

    // Remove demo request logs seeded by older builds. Real gateway request IDs
    // are UUIDs, while these sample rows used a stable req-seed-* prefix.
    conn.execute(
        "DELETE FROM request_logs WHERE request_id LIKE 'req-seed-%'",
        [],
    )?;

    // Seed default route profile on first run
    seed_default_route_profile(conn)?;

    // Pet settings table
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS pet_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            pet_type TEXT NOT NULL DEFAULT 'robot',
            visible INTEGER NOT NULL DEFAULT 1,
            pos_x REAL NOT NULL DEFAULT 100.0,
            pos_y REAL NOT NULL DEFAULT 100.0
        );",
    )?;
    // Ensure pet_settings has exactly one row
    let pet_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM pet_settings", [], |row| row.get(0))?;
    // 新装默认隐藏桌宠，主动说话默认开启，仅显示时生效。已有的行不动。
    if pet_count == 0 {
        add_column_if_missing(conn, "pet_settings", "proactive_enabled", "INTEGER")?;
        conn.execute(
            "INSERT INTO pet_settings (id, pet_type, visible, pos_x, pos_y, proactive_enabled)
             VALUES (1, 'robot', 0, 100.0, 100.0, 1)",
            [],
        )?;
    }

    Ok(())
}

fn seed_default_providers(conn: &Connection) -> Result<(), AppError> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM providers", [], |row| row.get(0))?;
    if count > 0 {
        return Ok(());
    }

    let now = chrono::Utc::now().to_rfc3339();

    conn.execute(
        "INSERT INTO providers (id, name, provider_type, base_url, default_model, reasoning_model, supported_models, anthropic_base_url, responses_base_url, protocol, timeout_seconds, status, enabled, is_active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1, 1, ?13, ?13)",
        rusqlite::params![
            uuid::Uuid::new_v4().to_string(),
            "DeepSeek",
            "deepseek",
            "https://api.deepseek.com",
            "deepseek-flash",
            "deepseek-v4-pro",
            r#"["deepseek-flash","deepseek-v4-pro"]"#,
            "https://api.deepseek.com/anthropic",
            "https://api.deepseek.com",
            r#"["openai_chat_completions","openai_responses","anthropic_messages"]"#,
            120,
            "not_tested",
            &now,
        ],
    )?;

    // Set active_provider_id in gateway_settings
    let active_id: Option<String> = conn
        .query_row(
            "SELECT id FROM providers WHERE is_active = 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok();

    if let Some(id) = active_id {
        conn.execute(
            "UPDATE gateway_settings SET active_provider_id = ?1, updated_at = ?2 WHERE id = 1",
            rusqlite::params![&id, &now],
        )?;
    }

    Ok(())
}

fn seed_default_route_profile(conn: &Connection) -> Result<(), AppError> {
    let now = chrono::Utc::now().to_rfc3339();

    let active_provider_id: Option<String> = conn
        .query_row(
            "SELECT id FROM providers WHERE is_active = 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok();

    let mut stmt = conn.prepare(
        "SELECT id FROM providers WHERE enabled = 1 ORDER BY is_active DESC, created_at ASC",
    )?;
    let provider_ids: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .filter_map(|r| r.ok())
        .collect();

    let default_codes = serde_json::json!([402, 429, 500, 502, 503, 504]).to_string();
    let default_kw = serde_json::json!([
        "quota",
        "insufficient balance",
        "rate limit",
        "too many requests",
        "timeout"
    ])
    .to_string();

    // Seed one default profile per protocol (skip if already exists for that protocol)
    let profiles = [
        ("Codex Default", "openai_responses"),
        ("Claude Code Default", "anthropic_messages"),
        ("Chat Completions Default", "openai_chat_completions"),
    ];

    for (name, protocol) in profiles {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM route_profiles WHERE input_protocol = ?1",
            [protocol],
            |row| row.get(0),
        )?;
        if exists > 0 {
            continue;
        }

        let profile_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO route_profiles (id, name, client_type, input_protocol, mode, active_provider_id, enabled, is_default, created_at, updated_at)
             VALUES (?1, ?2, '', ?3, 'manual', ?4, 1, 1, ?5, ?5)",
            rusqlite::params![&profile_id, name, protocol, &active_provider_id, &now],
        )?;

        for (i, pid) in provider_ids.iter().enumerate() {
            conn.execute(
                "INSERT INTO route_profile_providers (id, route_profile_id, provider_id, priority, enabled, max_retries, cooldown_seconds, failover_on_status_codes, failover_on_error_keywords, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, 0, 600, ?5, ?6, ?7, ?7)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), &profile_id, pid, (i + 1) as i64, &default_codes, &default_kw, &now],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO provider_runtime_status (provider_id, available, consecutive_failures, quota_exhausted, updated_at) VALUES (?1, 1, 0, 0, ?2)",
                rusqlite::params![pid, &now],
            )?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_migrations_creates_tables() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        assert!(tables.contains(&"providers".to_string()));
        assert!(tables.contains(&"gateway_settings".to_string()));
        assert!(tables.contains(&"request_logs".to_string()));
        assert!(tables.contains(&"app_settings".to_string()));
        assert!(tables.contains(&"route_profiles".to_string()));
        assert!(tables.contains(&"config_backups".to_string()));
        assert!(tables.contains(&"client_apply_history".to_string()));
        assert!(tables.contains(&"pet_settings".to_string()));
        assert!(tables.contains(&"provider_runtime_status".to_string()));
    }

    #[test]
    fn run_migrations_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        run_migrations(&conn).unwrap(); // should not panic or error
    }

    #[test]
    fn v5_stats_covering_index_serves_lifetime_aggregates() {
        // request_logs 行里 trace_json 动辄数 KB,lifetime SUM 全表扫等于把
        // 整个库文件读一遍(实测 306MB 库冷缓存秒级)。覆盖索引让聚合只扫
        // 数 MB 的索引。断言:索引存在 + 查询计划确实走 COVERING INDEX。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_request_logs_stats'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "v5 应创建 idx_request_logs_stats");

        let plan: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT SUM(input_tokens), SUM(output_tokens), SUM(cost),
                    SUM(cache_read_tokens), SUM(cache_write_tokens) FROM request_logs",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan.contains("COVERING INDEX idx_request_logs_stats"),
            "lifetime 聚合应走覆盖索引,实际计划: {plan}"
        );
    }

    #[test]
    fn db_newer_than_app_is_rejected() {
        // 模拟用户装过更新版(user_version 高于当前 app),回退旧版启动应明确报错。
        let conn = Connection::open_in_memory().unwrap();
        set_user_version(&conn, CURRENT_SCHEMA_VERSION + 1).unwrap();
        assert!(run_migrations(&conn).is_err(), "schema 高于 app 支持应报错");
    }

    #[test]
    fn run_migrations_sets_user_version() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), 0, "new DB starts at 0");
        run_migrations(&conn).unwrap();
        assert_eq!(
            get_user_version(&conn).unwrap(),
            CURRENT_SCHEMA_VERSION,
            "migrations should bump user_version to current"
        );
    }

    #[test]
    fn run_migrations_skips_baseline_when_already_v1() {
        // 模拟"已升级到 v1"的 DB:跑完 baseline + 手工 set user_version=1。
        // 再跑 run_migrations 应该跳过 baseline(不重建表),但跑 v2 ALTER 推到 v2。
        let conn = Connection::open_in_memory().unwrap();
        legacy_baseline_v1(&conn).unwrap();
        set_user_version(&conn, 1).unwrap();
        run_migrations(&conn).unwrap();
        // 推到当前版本
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        // v2 加的新列存在
        let has_col: bool = conn
            .prepare("SELECT codex_compact_enabled FROM gateway_settings LIMIT 0")
            .is_ok();
        assert!(has_col, "v2 ALTER 应加上 codex_compact_enabled 列");
    }

    #[test]
    fn migration_v3_adds_model_context_windows() {
        // 复现 bug:user_version=2 的老库升级时必须加上 model_context_windows 列。
        // 之前误把该列加在 legacy_baseline_v1(老用户 user_version≥1 后不再执行),
        // 导致列缺失、providers 查询 "no such column" 报错、UI 供应商列表全空。
        let conn = Connection::open_in_memory().unwrap();
        legacy_baseline_v1(&conn).unwrap();
        set_user_version(&conn, 2).unwrap();
        assert!(
            conn.prepare("SELECT model_context_windows FROM providers LIMIT 0")
                .is_err(),
            "v2 库此时不该有该列"
        );
        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        assert!(
            conn.prepare("SELECT model_context_windows FROM providers LIMIT 0")
                .is_ok(),
            "v3 迁移应加上 model_context_windows 列"
        );
    }

    #[test]
    fn migration_v4_adds_source_timestamp_index() {
        // v4:(source, timestamp) 复合索引,修 Dashboard 大库冷缓存首屏慢
        // (gateway 过滤查询此前全表扫 / 单列索引回表过滤 source)。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let has_index: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type='index' AND name='idx_request_logs_source_timestamp'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap();
        assert!(has_index, "v4 迁移应建 (source, timestamp) 复合索引");
    }

    #[test]
    fn legacy_db_without_user_version_gets_migrated() {
        // 已有 1.3.6 用户的真实路径:DB 已有完整 schema,但 user_version 还是 0。
        // 第一次跑新 run_migrations 应该:跑一遍 baseline(全 idempotent,无副作用)+ 推到当前 version。
        let conn = Connection::open_in_memory().unwrap();
        // 先跑一遍模拟已升级到 1.3.6 schema
        legacy_baseline_v1(&conn).unwrap();
        // user_version 仍是 0(1.3.6 没设)
        assert_eq!(get_user_version(&conn).unwrap(), 0);
        // 模拟用户升级到下一版后首次启动
        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        // 数据仍在(没被破坏)
        let provider_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM providers", [], |r| r.get(0))
            .unwrap();
        assert!(provider_count > 0, "seed providers 应仍存在");
    }

    #[test]
    fn existing_v5_db_gets_cost_alert_columns_on_upgrade() {
        // 复现 2026-06 实际事故:存量用户 DB 已 current=5,但缺 cost_alert 列
        // ——因为该列曾被错误塞进 legacy_baseline_v1(只对全新 DB 跑),current>=1
        // 的存量用户跑不到、永远漏列,升级后 gateway_settings::get()(查全部列)崩。
        // 修复后 cost_alert 改由 v6 versioned migration 补,此测试锁死这条升级路径。
        let conn = Connection::open_in_memory().unwrap();
        // 构造真实的 v5 DB:baseline + v2 的 codex_compact 列(versioned 列不在 baseline)。
        // 这样 gateway_settings 拥有除 v6 cost_alert 外的全部列,精确复现存量 v5 用户。
        legacy_baseline_v1(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE gateway_settings ADD COLUMN codex_compact_enabled INTEGER NOT NULL DEFAULT 1;
             ALTER TABLE gateway_settings ADD COLUMN codex_compact_summary_max_tokens INTEGER NOT NULL DEFAULT 1500;",
        )
        .unwrap();
        set_user_version(&conn, 5).unwrap(); // 模拟已升级到 v5 的存量用户

        // 前提自检:此时确实缺 cost_alert 列,否则升级补列路径没被测到。
        assert!(
            conn.prepare("SELECT cost_alert_enabled FROM gateway_settings LIMIT 0")
                .is_err(),
            "v5 存量 DB 不应有 cost_alert 列,否则测不到 v6 补列"
        );

        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);

        // v6 补列后 get() 必须成功、不报 DATABASE_ERROR。
        let settings = crate::storage::gateway_settings::get(&conn)
            .expect("v5 存量 DB 升级后 gateway_settings::get() 必须成功");
        assert_eq!(settings.id, 1);
        assert!(!settings.cost_alert_enabled);
        assert!(settings.cost_alert_threshold.is_none());
    }

    #[test]
    fn v6_migration_is_idempotent_on_manually_patched_db() {
        // 边缘:有 DB 曾被手动补过 cost_alert 列(线上热修),current 仍 5。
        // v6 的幂等守卫必须跳过 ALTER,不能因列已存在而报错导致启动失败。
        let conn = Connection::open_in_memory().unwrap();
        legacy_baseline_v1(&conn).unwrap();
        // 真实 v5 DB(含 codex_compact)+ 线上热修手动补过的 cost_alert 列。
        conn.execute_batch(
            "ALTER TABLE gateway_settings ADD COLUMN codex_compact_enabled INTEGER NOT NULL DEFAULT 1;
             ALTER TABLE gateway_settings ADD COLUMN codex_compact_summary_max_tokens INTEGER NOT NULL DEFAULT 1500;
             ALTER TABLE gateway_settings ADD COLUMN cost_alert_enabled INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE gateway_settings ADD COLUMN cost_alert_threshold REAL;",
        )
        .unwrap();
        set_user_version(&conn, 5).unwrap();

        run_migrations(&conn).expect("已手动补列的 DB 跑 v6 不应报错");
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        assert!(crate::storage::gateway_settings::get(&conn).is_ok());
    }

    #[test]
    fn existing_v6_db_gets_request_body_limit_column_on_upgrade() {
        let conn = Connection::open_in_memory().unwrap();
        legacy_baseline_v1(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE gateway_settings ADD COLUMN codex_compact_enabled INTEGER NOT NULL DEFAULT 1;
             ALTER TABLE gateway_settings ADD COLUMN codex_compact_summary_max_tokens INTEGER NOT NULL DEFAULT 1500;
             ALTER TABLE gateway_settings ADD COLUMN cost_alert_enabled INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE gateway_settings ADD COLUMN cost_alert_threshold REAL;",
        )
        .unwrap();
        set_user_version(&conn, 6).unwrap();

        assert!(conn
            .prepare("SELECT request_body_limit_mb FROM gateway_settings LIMIT 0")
            .is_err());

        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let settings = crate::storage::gateway_settings::get(&conn)
            .expect("v6 存量 DB 升级后 gateway_settings::get() 必须成功");
        assert_eq!(settings.request_body_limit_mb, 32);
    }

    #[test]
    fn wake_settings_are_added_with_product_defaults() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let values: (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT wake_enabled, wake_request_control,
                        wake_cooldown_seconds, wake_keep_display_awake
                 FROM gateway_settings WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("wake settings migration should add all columns");

        assert_eq!(values, (1, 0, 900, 0));
    }

    #[test]
    fn run_migrations_seeds_gateway_settings() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM gateway_settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn run_migrations_seeds_pet_settings() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let pet_type: String = conn
            .query_row("SELECT pet_type FROM pet_settings WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pet_type, "robot");
    }

    #[test]
    fn run_migrations_seeds_deepseek_v4_provider() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let provider_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM providers", [], |r| r.get(0))
            .unwrap();
        assert_eq!(provider_count, 1, "首次初始化只应创建一个默认供应商");
        let (default_model, reasoning_model, supported_models, anthropic_base_url, responses_base_url, protocol): (
            String,
            String,
            String,
            String,
            String,
            String,
        ) = conn
            .query_row(
                "SELECT default_model, reasoning_model, supported_models, anthropic_base_url, responses_base_url, protocol FROM providers WHERE provider_type='deepseek'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(default_model, "deepseek-flash");
        assert_eq!(reasoning_model, "deepseek-v4-pro");
        assert_eq!(supported_models, r#"["deepseek-flash","deepseek-v4-pro"]"#);
        assert_eq!(anthropic_base_url, "https://api.deepseek.com/anthropic");
        assert_eq!(responses_base_url, "https://api.deepseek.com");
        assert!(protocol.contains("anthropic_messages"));
        assert!(protocol.contains("openai_responses"));
    }

    #[test]
    fn startup_backfills_native_responses_once_for_official_deepseek() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let id: String = conn
            .query_row(
                "SELECT id FROM providers WHERE provider_type='deepseek'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // 模拟旧库尚未跑过本次数据迁移。
        conn.execute(
            "DELETE FROM app_settings WHERE key = ?1",
            [DEEPSEEK_NATIVE_RESPONSES_MIGRATION_KEY],
        )
        .unwrap();
        conn.execute(
            "UPDATE providers SET responses_base_url = NULL,
                protocol = ?1 WHERE id = ?2",
            rusqlite::params![r#"["openai_chat_completions","anthropic_messages"]"#, &id],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let (responses_base_url, protocol): (String, String) = conn
            .query_row(
                "SELECT responses_base_url, protocol FROM providers WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(responses_base_url, "https://api.deepseek.com");
        assert!(protocol.contains("openai_responses"));

        // 用户之后手动关闭 Responses / 清空端点：再次启动不能再被覆盖。
        conn.execute(
            "UPDATE providers SET responses_base_url = NULL,
                protocol = ?1 WHERE id = ?2",
            rusqlite::params![r#"["openai_chat_completions","anthropic_messages"]"#, &id],
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let (responses_base_url, protocol): (Option<String>, String) = conn
            .query_row(
                "SELECT responses_base_url, protocol FROM providers WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(responses_base_url, None);
        assert!(!protocol.contains("openai_responses"));
    }

    #[test]
    fn startup_does_not_inject_native_responses_for_custom_deepseek_proxy() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let id: String = conn
            .query_row(
                "SELECT id FROM providers WHERE provider_type='deepseek'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "UPDATE providers SET base_url = 'https://proxy.example.com/v1',
                responses_base_url = NULL,
                protocol = ?1 WHERE id = ?2",
            rusqlite::params![r#"["openai_chat_completions","anthropic_messages"]"#, &id],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let responses_base_url: Option<String> = conn
            .query_row(
                "SELECT responses_base_url FROM providers WHERE id = ?1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(responses_base_url, None);
    }

    #[test]
    fn startup_renames_retired_deepseek_models_to_deepseek_flash() {
        // ≤2.0.6 的存量库：deepseek-v4-flash / vision-exp 在默认模型、模型列表、
        // 能力矩阵、映射、路由覆盖里。上游只剩 deepseek-flash(原生视觉)和 deepseek-v4-pro。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let id: String = conn
            .query_row(
                "SELECT id FROM providers WHERE provider_type='deepseek'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "UPDATE providers SET default_model = 'deepseek-v4-flash',
                reasoning_model = 'deepseek-v4-flash-vision-exp',
                supported_models = ?1, model_capabilities = ?2, model_mapping = ?3 WHERE id = ?4",
            rusqlite::params![
                r#"["deepseek-v4-flash","deepseek-v4-pro","deepseek-v4-flash-vision-exp"]"#,
                r#"{"deepseek-v4-flash":["text","reasoning","tools"],"deepseek-v4-pro":["text","reasoning","tools"],"deepseek-v4-flash-vision-exp":["text","vision"]}"#,
                r#"{"gpt-5.5":"deepseek-v4-pro","gpt-5.4-mini":"deepseek-v4-flash","gpt-image":"deepseek-v4-flash-vision-exp"}"#,
                &id,
            ],
        )
        .unwrap();
        conn.execute(
            "UPDATE route_profile_providers SET model_override = 'deepseek-v4-flash' WHERE provider_id = ?1",
            [&id],
        )
        .unwrap();

        run_migrations(&conn).unwrap();

        let (default_model, reasoning, supported, caps, mapping): (
            String,
            String,
            String,
            String,
            String,
        ) = conn
            .query_row(
                "SELECT default_model, reasoning_model, supported_models, model_capabilities, model_mapping FROM providers WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(default_model, "deepseek-flash");
        assert_eq!(reasoning, "deepseek-flash");
        assert_eq!(supported, r#"["deepseek-flash","deepseek-v4-pro"]"#);
        let caps: serde_json::Value = serde_json::from_str(&caps).unwrap();
        assert!(caps.get("deepseek-v4-flash").is_none());
        assert!(caps.get("deepseek-v4-flash-vision-exp").is_none());
        assert_eq!(
            caps["deepseek-flash"],
            serde_json::json!(["text", "reasoning", "tools", "vision"])
        );
        assert_eq!(
            caps["deepseek-v4-pro"],
            serde_json::json!(["text", "reasoning", "tools"])
        );
        let mapping: serde_json::Value = serde_json::from_str(&mapping).unwrap();
        assert_eq!(mapping["gpt-5.5"], "deepseek-v4-pro");
        assert_eq!(mapping["gpt-5.4-mini"], "deepseek-flash");
        assert_eq!(mapping["gpt-image"], "deepseek-flash");
        let overrides: Vec<Option<String>> = conn
            .prepare("SELECT model_override FROM route_profile_providers WHERE provider_id = ?1")
            .unwrap()
            .query_map([&id], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!overrides.is_empty());
        assert!(overrides
            .iter()
            .all(|o| o.as_deref() == Some("deepseek-flash")));
    }

    #[test]
    fn startup_leaves_current_deepseek_flash_caps_alone() {
        // 已经是新模型名的库不动：用户手动去掉 deepseek-flash 的 vision 要被尊重。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let caps = r#"{"deepseek-flash":["text","tools"]}"#;
        conn.execute(
            "UPDATE providers SET model_capabilities = ?1 WHERE provider_type='deepseek'",
            [caps],
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let after: String = conn
            .query_row(
                "SELECT model_capabilities FROM providers WHERE provider_type='deepseek'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after, caps);
    }

    #[test]
    fn existing_v11_db_gets_route_template_snapshots_table() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch("DROP TABLE route_template_snapshots;")
            .unwrap();
        set_user_version(&conn, 11).unwrap();
        assert!(
            conn.prepare("SELECT route_profile_id FROM route_template_snapshots LIMIT 0")
                .is_err(),
            "v11 存量库不应有路由模板快照表"
        );

        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        assert!(
            conn.prepare("SELECT route_profile_id FROM route_template_snapshots LIMIT 0")
                .is_ok(),
            "v12 应创建 route_template_snapshots"
        );
    }

    #[test]
    fn existing_v8_db_gets_cost_budget_columns() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE gateway_settings DROP COLUMN cost_budget_enabled;
             ALTER TABLE gateway_settings DROP COLUMN cost_budget_threshold;
             ALTER TABLE gateway_settings DROP COLUMN cost_budget_strategy;",
        )
        .unwrap();
        set_user_version(&conn, 8).unwrap();
        assert!(
            conn.prepare("SELECT cost_budget_enabled FROM gateway_settings LIMIT 0")
                .is_err(),
            "v8 存量库不应有 cost_budget 列"
        );

        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        crate::storage::gateway_settings::get(&conn)
            .expect("v8 升级后 gateway_settings::get() 必须成功");
        assert!(conn
            .prepare("SELECT cost_budget_enabled FROM gateway_settings LIMIT 0")
            .is_ok());
    }

    #[test]
    fn existing_v9_db_gets_auto_compact_columns() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE gateway_settings DROP COLUMN auto_compact_enabled;
             ALTER TABLE gateway_settings DROP COLUMN auto_compact_usage_percent;",
        )
        .unwrap();
        set_user_version(&conn, 9).unwrap();
        assert!(conn
            .prepare("SELECT auto_compact_enabled FROM gateway_settings LIMIT 0")
            .is_err());

        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        crate::storage::gateway_settings::get(&conn)
            .expect("v9 升级后 gateway_settings::get() 必须成功");
    }

    #[test]
    fn existing_v10_db_gets_proxy_and_route_profile_id() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_request_logs_session_id;
             DROP INDEX IF EXISTS idx_request_logs_route_profile_id;
             DROP INDEX IF EXISTS idx_request_logs_profile_time;
             DROP INDEX IF EXISTS idx_request_logs_profile_failed;
             DROP INDEX IF EXISTS idx_request_logs_profile_switched;
             ALTER TABLE gateway_settings DROP COLUMN outbound_proxy_enabled;
             ALTER TABLE gateway_settings DROP COLUMN outbound_proxy_url;
             ALTER TABLE request_logs DROP COLUMN route_profile_id;",
        )
        .unwrap();
        set_user_version(&conn, 10).unwrap();
        assert!(conn
            .prepare("SELECT outbound_proxy_enabled FROM gateway_settings LIMIT 0")
            .is_err());
        assert!(conn
            .prepare("SELECT route_profile_id FROM request_logs LIMIT 0")
            .is_err());

        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        crate::storage::gateway_settings::get(&conn)
            .expect("v10 升级后 gateway_settings::get() 必须成功");
        assert!(conn
            .prepare("SELECT route_profile_id FROM request_logs LIMIT 0")
            .is_ok());
    }

    #[test]
    fn partially_applied_v2_is_recovered() {
        // 复现:v2 两条 ALTER 之间失败,第一列已加但 user_version 仍是 1。
        // 旧实现下次启动报 "duplicate column" 且永远起不来。
        let conn = Connection::open_in_memory().unwrap();
        legacy_baseline_v1(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE gateway_settings ADD COLUMN codex_compact_enabled INTEGER NOT NULL DEFAULT 1;",
        )
        .unwrap();
        set_user_version(&conn, 1).unwrap();

        run_migrations(&conn).expect("部分应用的 v2 必须能继续迁移");
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        assert!(crate::storage::gateway_settings::get(&conn).is_ok());
    }

    #[test]
    fn partially_applied_v3_is_recovered() {
        let conn = Connection::open_in_memory().unwrap();
        legacy_baseline_v1(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE gateway_settings ADD COLUMN codex_compact_enabled INTEGER NOT NULL DEFAULT 1;
             ALTER TABLE gateway_settings ADD COLUMN codex_compact_summary_max_tokens INTEGER NOT NULL DEFAULT 1500;
             ALTER TABLE providers ADD COLUMN model_context_windows TEXT;",
        )
        .unwrap();
        set_user_version(&conn, 2).unwrap();
        run_migrations(&conn).expect("已存在 model_context_windows 列时 v3 应幂等");
        assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn failed_version_step_rolls_back_schema_and_version() {
        // 每个版本步骤 + user_version bump 在同一事务:失败时既不留半截 schema,也不 bump。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch("DROP TABLE route_template_snapshots;")
            .unwrap();
        set_user_version(&conn, 11).unwrap();
        let err = run_versioned_step(&conn, 12, |c| {
            c.execute_batch(
                "CREATE TABLE route_template_snapshots (route_profile_id TEXT PRIMARY KEY);",
            )?;
            Err(AppError::internal("injected failure"))
        });
        assert!(err.is_err());
        assert_eq!(get_user_version(&conn).unwrap(), 11);
        assert!(
            conn.prepare("SELECT 1 FROM route_template_snapshots")
                .is_err(),
            "失败步骤里建的表必须回滚"
        );
        assert!(conn.is_autocommit());
    }

    #[test]
    fn v11_backfill_tolerates_malformed_trace_json() {
        // trace_json 超过 1MB 时会被截断并追加标记,变成非法 JSON;
        // json_extract 对非法 JSON 直接报错,会让 v11 迁移失败、应用无法启动。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_request_logs_route_profile_id;
             DROP INDEX IF EXISTS idx_request_logs_profile_time;
             DROP INDEX IF EXISTS idx_request_logs_profile_failed;
             DROP INDEX IF EXISTS idx_request_logs_profile_switched;
             ALTER TABLE request_logs DROP COLUMN route_profile_id;
             INSERT INTO request_logs (id, request_id, timestamp, trace_json)
               VALUES ('bad', 'bad', '2026-01-01T00:00:00+00:00', '{\"route_decision\":{\"profile_id\":\"rp');
             INSERT INTO request_logs (id, request_id, timestamp, trace_json)
               VALUES ('ok', 'ok', '2026-01-01T00:00:00+00:00', '{\"route_decision\":{\"profile_id\":\"rp1\"}}');",
        )
        .unwrap();
        set_user_version(&conn, 10).unwrap();
        run_migrations(&conn).expect("非法 trace_json 不应阻塞迁移");
        let rp: Option<String> = conn
            .query_row(
                "SELECT route_profile_id FROM request_logs WHERE id = 'ok'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rp.as_deref(), Some("rp1"));
    }

    #[test]
    fn migrations_add_cache_price_columns() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        assert!(conn
            .prepare("SELECT cache_read_price, cache_write_price FROM model_pricing LIMIT 0")
            .is_ok());
    }

    #[test]
    fn existing_db_gets_new_default_prices_on_startup_and_backfill_fills_costs() {
        // 复现:ensure_defaults 只在 legacy_baseline_v1(新装)里跑,存量用户永远拿不到
        // catalog 新增模型的默认价,cost 一直 NULL,预算闸门失明。
        // 迁移只负责补默认价(幂等、快);历史 cost 回填由启动后的后台任务做,不挡启动。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute(
            "DELETE FROM model_pricing WHERE id = 'default_deepseek_deepseek-v4-pro'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO request_logs (id, request_id, timestamp, provider, model, input_tokens, output_tokens, cost, source)
             VALUES ('r', 'r', '2026-01-01T00:00:00+00:00', 'deepseek', 'deepseek-v4-pro', 1000, 500, NULL, 'gateway')",
            [],
        )
        .unwrap();
        assert!(crate::storage::pricing::get_price(&conn, "deepseek", "deepseek-v4-pro").is_none());

        run_migrations(&conn).unwrap();

        assert!(crate::storage::pricing::get_price(&conn, "deepseek", "deepseek-v4-pro").is_some());
        let cost = |conn: &Connection| -> Option<f64> {
            conn.query_row("SELECT cost FROM request_logs WHERE id = 'r'", [], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert!(cost(&conn).is_none(), "迁移本身不做全表回填");
        assert_eq!(crate::storage::pricing::backfill_costs(&conn).unwrap(), 1);
        assert!(cost(&conn).is_some(), "后台回填应补上历史 NULL cost");
    }

    #[test]
    fn very_old_schema_upgrade_then_backfill_fills_costs() {
        // 1.3.x 以前的库:request_logs 还没有 cost / source / cache_* 列,user_version=0。
        // 回填曾在 baseline 里、source 与 cache 列加上之前执行,必然报错且之后不再重试。
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE request_logs (
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, timestamp TEXT NOT NULL,
                client TEXT, provider TEXT, model TEXT, route TEXT, status_code INTEGER,
                latency_ms INTEGER, input_tokens INTEGER, output_tokens INTEGER,
                raw_request TEXT, converted_request TEXT, raw_response TEXT,
                converted_response TEXT, sse_events TEXT, tool_calls TEXT, error_message TEXT
             );
             INSERT INTO request_logs (id, request_id, timestamp, provider, model, input_tokens, output_tokens)
             VALUES ('old', 'old', '2025-01-01T00:00:00+00:00', 'deepseek', 'deepseek-v4-pro', 1000, 500);",
        )
        .unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), 0);

        run_migrations(&conn).expect("超老 schema 必须能升级");
        let updated = crate::storage::pricing::backfill_costs(&conn).expect("列齐后回填不应报错");
        assert_eq!(updated, 1);
        let (inp, out) =
            crate::storage::pricing::get_price(&conn, "deepseek", "deepseek-v4-pro").unwrap();
        let cost: f64 = conn
            .query_row("SELECT cost FROM request_logs WHERE id = 'old'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!((cost - (1000.0 * inp + 500.0 * out) / 1e6).abs() < 1e-12);
        assert_eq!(
            crate::storage::pricing::backfill_costs(&conn).unwrap(),
            0,
            "幂等"
        );
    }

    #[test]
    fn partially_applied_multi_column_steps_are_recovered() {
        // ≤2.0.5 迁移不在事务里:多列步骤可能只加了第一列就崩溃,user_version 未 bump。
        // 旧守卫只看第一列,会跳过整步,之后 gateway_settings::get() 报 no such column。
        let cases: &[(u32, &str, &[&str])] = &[
            (6, "gateway_settings", &["cost_alert_threshold"]),
            (
                8,
                "gateway_settings",
                &[
                    "wake_request_control",
                    "wake_cooldown_seconds",
                    "wake_keep_display_awake",
                ],
            ),
            (
                9,
                "gateway_settings",
                &["cost_budget_threshold", "cost_budget_strategy"],
            ),
            (10, "gateway_settings", &["auto_compact_usage_percent"]),
            (11, "gateway_settings", &["outbound_proxy_url"]),
        ];
        for (step, table, dropped) in cases {
            let conn = Connection::open_in_memory().unwrap();
            run_migrations(&conn).unwrap();
            for col in dropped.iter() {
                conn.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {col};"))
                    .unwrap();
            }
            set_user_version(&conn, step - 1).unwrap();

            run_migrations(&conn)
                .unwrap_or_else(|e| panic!("v{step} 半截状态必须能继续迁移: {}", e.message));
            for col in dropped.iter() {
                assert!(
                    has_column(&conn, table, col).unwrap(),
                    "v{step} 应补回缺失列 {col}"
                );
            }
            assert_eq!(get_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
            crate::storage::gateway_settings::get(&conn)
                .unwrap_or_else(|e| panic!("v{step} 恢复后 get() 必须成功: {}", e.message));
        }
    }

    #[test]
    fn partially_applied_baseline_probe_columns_are_recovered() {
        // baseline 的健康探测四列同样是一次 execute_batch,旧版可能只加了第一列。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE provider_runtime_status DROP COLUMN last_probe_at;
             ALTER TABLE provider_runtime_status DROP COLUMN last_probe_latency_ms;
             ALTER TABLE provider_runtime_status DROP COLUMN last_probe_error;",
        )
        .unwrap();
        set_user_version(&conn, 0).unwrap();
        run_migrations(&conn).expect("baseline 半截状态必须能继续迁移");
        for col in ["last_probe_at", "last_probe_latency_ms", "last_probe_error"] {
            assert!(
                has_column(&conn, "provider_runtime_status", col).unwrap(),
                "{col}"
            );
        }
    }

    #[test]
    fn schema_version_stays_12_so_v205_can_still_open_db() {
        // 2.0.5 遇到 user_version > 12 会拒绝启动(桌面端 setup panic)。缓存单价两列
        // 只是 nullable 新列,不 bump 版本,用幂等补列,保证用户降级回 2.0.5 仍能打开库。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), 12);
        assert!(has_column(&conn, "model_pricing", "cache_read_price").unwrap());
        assert!(has_column(&conn, "model_pricing", "cache_write_price").unwrap());

        let schema = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT COALESCE(sql, '') FROM sqlite_master ORDER BY type, name")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = schema(&conn);
        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), 12);
        assert_eq!(schema(&conn), before, "第二次跑迁移应无 schema 变化");
    }

    #[test]
    fn v12_db_without_cache_price_columns_gets_them() {
        // 2.0.5 创建的库:user_version=12,model_pricing 没有缓存单价列。
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE model_pricing DROP COLUMN cache_read_price;
             ALTER TABLE model_pricing DROP COLUMN cache_write_price;",
        )
        .unwrap();
        set_user_version(&conn, 12).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(get_user_version(&conn).unwrap(), 12);
        assert!(has_column(&conn, "model_pricing", "cache_read_price").unwrap());
        assert!(has_column(&conn, "model_pricing", "cache_write_price").unwrap());
    }
}
