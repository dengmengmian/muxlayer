# 数据模型（Data Model）

> 存储决策：**全部复用现有 `agentgate.db`（SQLite WAL，r2d2）**，不新建数据库；新增表通过 `storage/migrations.rs::ensure_additive_tables` 以 `CREATE TABLE IF NOT EXISTS` 幂等创建（遵循该文件 114–115 行注释：空的新表对旧版本无害、不 bump `CURRENT_SCHEMA_VERSION`）。时间字段沿用现有 `created_at TEXT`（RFC3339），路径用 TEXT 存原始 UTF-8；非 UTF-8 路径在运行期用 `OsString` 处理，落库用 `to_string_lossy` 并在记录中带 `lossy` 标记（隔离 journal 仅在无法避免时这样做；正常路径均为 UTF-8）。
> 证据：`architecture/existing-muxlayer-audit.md`（schema v12、23 表、apply_history 命名范式）。

## 1. 核心类型（`crates/muxlayer-cleanup::model`，serde + specta 导出）

```rust
pub enum Tier { A, B, C, D, E, F }            // 见 rule-engine.md §5 / security/cleanup-risk-matrix.md
pub enum Evidence { ExactBundleId, ContainerMetadata, AppGroupEntitlement, LaunchAgentProgram, PkgReceipt,
                    LaunchAgentLabel, PathConvention, NameHeuristic, ProjectContext, CargoMetadata, GitPorcelain, Rule }
pub enum Confidence { Certain, Likely, Heuristic, Unknown }
pub enum ItemAction { DirectDelete, Quarantine, Trash, GuideOfficialUninstaller, GitWorktreeRemove, GitBranchDelete, PruneWorktree }

pub struct SizeInfo {                 // 口径见 disk-accounting.md
  pub logical_bytes: u64,
  pub allocated_bytes: u64,           // Σ st_blocks*512（未去重）
  pub unique_allocated_bytes: u64,    // 按 (dev,ino) 去重
  pub reclaimable_est_bytes: u64,     // 仅可确认释放部分
  pub shared_hardlink_bytes: u64,     // nlink>1 且无法确认全部链接在选区内
  pub clone_uncertain: bool,          // APFS：未做 clone-id 去重前为 true（R2 后可精确）
}
pub struct FileIdentity { pub dev: u64, pub ino: u64, pub kind: FileKind, pub size: u64, pub mtime_ms: i64, pub nlink: u32 }
pub struct DirIdentity { pub root: FileIdentity, pub newest_mtime_ms: i64, pub files: u64, pub dirs: u64 }

pub struct CleanupItem {
  pub id: String,                     // 会话内稳定 id（如 hash(rule_id,path)）
  pub rule_id: String, pub rule_version: u32, pub tier: Tier, pub evidence: Evidence, pub confidence: Confidence,
  pub action: ItemAction, pub default_selected: bool, pub batch_allowed: bool,
  pub title_key: String, pub reason_key: String, pub impact_key: Option<String>,
  pub path: PathBuf, pub related_paths: Vec<PathBuf>,   // 例如 Worktree + 仓库
  pub size: SizeInfo, pub identity: Option<DirIdentity>, pub recoverable: bool,
  pub guards: Vec<Guard>,             // NoBuildLock / NotRunning(bundle) / GitClean / ...
  pub extra: serde_json::Value,       // 类型专属结构化数据（cargo profile、worktree 状态、app evidence 等）
}

pub struct ScanRequest { pub roots: Vec<PathBuf>, pub excludes: Vec<PathBuf>, pub profile: ScanProfile,
  pub max_depth: Option<u32>, pub same_file_system: bool, pub include_hidden: bool, pub thresholds: Thresholds }
pub struct ScanResult { pub scan_id: String, pub generation: u64, pub profile: ScanProfile,
  pub roots: Vec<PathBuf>, pub items: Vec<CleanupItem>, pub aggregates: Option<AggregateTree>,
  pub errors: ScanErrors, pub incomplete: bool, pub duration_ms: u64, pub rule_set_version: String, pub created_at_ms: i64 }
pub struct ScanErrors { pub permission_denied: u64, pub not_found: u64, pub other: u64, pub samples: Vec<ScanErrorSample>, pub truncated: bool }
pub struct ScanErrorSample { pub path: PathBuf, pub kind: ErrorKind, pub message: String }

pub struct CleanupPlan { pub id: String, pub created_at_ms: i64, pub expires_at_ms: i64,
  pub scan_generation: u64, pub rule_set_version: String, pub app_version: String,
  pub items: Vec<PlanItem>, pub totals: PlanTotals, pub confirm_token: String, pub state: PlanState }
pub struct PlanItem { pub id: String, pub source_item: CleanupItem, pub action: ItemAction, pub estimate: SizeInfo,
  pub identity: Option<DirIdentity>, pub plan_specific: PlanItemExtra }
pub enum PlanState { Pending, Running, Completed, PartiallyCompleted, Cancelled, Failed, Expired, RecoveryRequired }
pub struct ItemOutcome { pub item_id: String, pub rule_id: String, pub title_key: String, pub path: PathBuf,
  pub status: OutcomeStatus, pub freed_bytes: u64, pub quarantined_bytes: u64, pub skipped_bytes: u64,
  pub error_code: Option<String>, pub error_message: Option<String>, pub detail_key: Option<String>,
  pub deleted_files: u64, pub skipped_files: u64, pub duration_ms: u64, pub lossy: bool }
pub enum OutcomeStatus { Pending, Running, Completed, PartiallyCompleted, Skipped, Cancelled, Failed, Blocked, RecoveryRequired }
pub struct CleanupReport { pub plan_id: String, pub status: PlanState, pub outcomes: Vec<ItemOutcome>,
  pub freed_by_items: u64, pub quarantined_bytes: u64, pub skipped_bytes: u64, pub failed_bytes: u64,
  pub volume_delta_bytes: Option<i64>, pub volume_id: String, pub started_at: String, pub finished_at: String }
```

## 2. SQLite 表（新增 5 张，全部 `CREATE TABLE IF NOT EXISTS`）

```sql
-- 1) 清理历史（摘要）
CREATE TABLE IF NOT EXISTS cleanup_history (
  id TEXT PRIMARY KEY,                -- plan_id（uuid）
  kind TEXT NOT NULL,                 -- smart | developer | rust | worktree | app_uninstall | leftovers | large_files | duplicates | quarantine_purge | custom
  status TEXT NOT NULL,               -- Completed | PartiallyCompleted | Cancelled | Failed | RecoveryRequired
  rule_set_version TEXT NOT NULL,
  app_version TEXT NOT NULL,
  items_total INTEGER NOT NULL,
  items_completed INTEGER NOT NULL,
  items_skipped INTEGER NOT NULL,
  items_failed INTEGER NOT NULL,
  freed_bytes INTEGER NOT NULL,       -- 逐项累计（实际释放）
  quarantined_bytes INTEGER NOT NULL, -- 隔离占用（不计入已释放）
  volume_delta_bytes INTEGER,         -- statfs 前后差（可空，外部噪声）
  volume_id TEXT,
  summary TEXT,                       -- 可读摘要（不含文件内容）
  started_at TEXT NOT NULL,
  finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_cleanup_history_time ON cleanup_history(started_at DESC);

-- 2) 历史逐项结果
CREATE TABLE IF NOT EXISTS cleanup_history_items (
  history_id TEXT NOT NULL REFERENCES cleanup_history(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  rule_id TEXT NOT NULL,
  path TEXT NOT NULL,
  status TEXT NOT NULL,               -- ItemOutcome 状态
  freed_bytes INTEGER NOT NULL DEFAULT 0,
  quarantined_bytes INTEGER NOT NULL DEFAULT 0,
  skipped_bytes INTEGER NOT NULL DEFAULT 0,
  error_code TEXT,
  detail TEXT,
  lossy INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (history_id, seq)
);

-- 3) 隔离区条目（journal 两阶段状态：moving | quarantined | restored | purged | failed | recovery_required）
CREATE TABLE IF NOT EXISTS cleanup_quarantine (
  entry_id TEXT PRIMARY KEY,          -- uuid
  plan_id TEXT NOT NULL,
  item_id TEXT NOT NULL,
  kind TEXT NOT NULL,                 -- file | dir | app_bundle | worktree_file | quarantine_root
  original_path TEXT NOT NULL,
  quarantine_path TEXT NOT NULL,      -- 必须在隔离根目录之内（containment 校验）
  volume_id TEXT NOT NULL,            -- dev 号或卷标识
  dev INTEGER NOT NULL,
  ino INTEGER NOT NULL,
  bytes INTEGER NOT NULL,             -- 移动前实测（unique allocated 口径）
  state TEXT NOT NULL,                -- moving | quarantined | restored | purged | failed | recovery_required
  reason_rule_id TEXT,
  created_at TEXT NOT NULL,
  expires_at TEXT,                    -- NULL = 永不自动清除（默认）
  restored_at TEXT,
  purged_at TEXT,
  lossy INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_cleanup_quarantine_state ON cleanup_quarantine(state, created_at);

-- 4) 用户保护规则（只能增加保护）
CREATE TABLE IF NOT EXISTS cleanup_protections (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,                 -- path | project | app | pattern | extension
  value TEXT NOT NULL,                -- 路径 / bundle_id / glob 模式（仅用于保护匹配，不用于清理范围）
  note TEXT,
  created_at TEXT NOT NULL,
  UNIQUE(kind, value)
);

-- 5) 清理设置（key-value，与 app_settings 分开避免污染现有语义）
CREATE TABLE IF NOT EXISTS cleanup_settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
```

**表设计要点**
- 不存全量文件列表/文件内容/哈希（扫描结果只在内存，历史只存结果摘要；最多 `cleanup_history_items` 每项一行，单次上限 500 行，超出折叠为汇总行并置 `detail='truncated'`）。
- `cleanup_quarantine` 是隔离与恢复的**唯一事实来源**（不依赖额外 JSON 文件）；`quarantine_path` 落库前用 `strip_prefix(quarantine_root)` 校验，读取时再次校验并拒绝 symlink（`lstat` inode 必须等于 `dev/ino`）。
- 历史保留策略：保留最近 200 条或 90 天（启动清理时执行 `DELETE` 旧记录；与 `request_logs` 的保留策略风格一致）；隔离区条目不被历史删除级联（无外键到 history）。
- 保护规则删除即时生效；扫描/执行时**每次**都重读保护表（不缓存为仅内存）。

## 3. 设置项（`cleanup_settings` 键）

| key | 默认 | 说明 |
| --- | --- | --- |
| `dev_roots` | `[]`（用户首次在 UI 选择；不默认 `$HOME`） | 开发根目录列表（JSON 数组） |
| `smart_scope` | 全部分类开启（除废纸篓外） | 智能清理类别开关 |
| `excluded_paths` | `[]` | 用户排除路径（与 protection 等价，也可由 protection kind=path 表达；统一用 protections 表，本 key 不重复） |
| `large_file_threshold_mb` | `500` | 大文件阈值 |
| `duplicate_min_size_mb` | `4` | 重复文件最小大小 |
| `quarantine_auto_purge_days` | `0`（永不） | 0=永不；7/14/30 |
| `keep_recent_days_rust` | `7` | Rust 增量/构建默认为最近 N 天保留 |
| `scan_concurrency` | `2` | 同时遍历的根数量（1–4） |
| `include_hidden` | `true` | 扫描包含隐藏文件 |
| `last_selected_tab` | `overview` | UI 记忆（非安全相关） |

## 4. 缓存（内存，非持久）

- `CleanupManager` 内：`scan_results: HashMap<scan_id, Arc<ScanResult>>`（最多 2 个，旧代次失效）；`plans: HashMap<plan_id, CleanupPlan>`（最多 20 个，TTL 10 分钟）；`active_scan: Option<ActiveScan>`（单飞 + `Arc<AtomicBool>` cancel）。
- 离开清理页面不清空历史，但取消活跃任务、丢弃 `ActiveScan`；`ScanResult` 在代次变化/超过 60s 后失效（`scanner-design.md` §6）。
- 不持久化扫描条目（隐私 + 体积）。

## 5. 数据迁移与兼容

- 新表在 `ensure_additive_tables` 中创建；不修改已有表；`PRAGMA user_version` 保持 12。
- 旧版 MuxLayer 读新库：不认识新表，不查询即无行为变化（与既有 additive tables 约定一致）。
- 降级/恢复隔离数据：`cleanup_quarantine` 中 `state in (moving, recovery_required)` 的条目在应用启动首次进入清理中心时对账（`cleanup-execution.md` §6），不会在启动时自动删除任何文件。
- `cleanup_history` 删除不触碰隔离区文件；隔离区清理只经显式 purge/restore。

## R0.1 数据模型增补（权威）

- **授权**：`crates/muxlayer-cleanup` 私有模块（`publish=false`、`license="UNLICENSED"`，D8），不继承 MIT；不改既有表/既有许可。
- **Rust 场景与行模型**：`RustScenario { id, projectId, targetDir, buildDir, buildState: idle|building|unknown, shared, rows[] }`；`RustRow { id, dir, category(incremental|fingerprint|build|deps|examples|doc|binary|unknown), profile, triple, sizeAllocated, status(cleanable|stat|protected|blocked|unknown|cleaned), flags{light,standard,full}, evidenceLevel, lockEvidence }`；R1 仅 `status=cleanable` 且 `flags.light` 且结构校验通过的 incremental 可选。
- **Worktree 模型**：`Worktree { id, repo, name, path, branch, head, main, locked, detached, dirty, staged, untracked, ignored[{name,kind:regen|protected,size}], integration: integrated|suspect|unmerged|unknown, evidence{type: ancestry|patch-id|squash|tree|merge-tree|diff-tree|none, baseRef?, text}, activeAgent: active|unknown|idle, building, build, source, other, total, protectedReasons[], buildEligible, buildCleanable, removable=false(R1) }`；仅 `integration=integrated`（祖先关系）且所有阻止条件为空（R2）可移除；`ignored.protected>0` 永久阻止。
- **计划快照**：`Plan { id, createdAt, expiresAt, scope: rust|dev|..., selectorSnapshot, items[{key,id,name,path,size,action:delete,meta}], totals{count,bytes}, meta{scenarioKey,projectId,targetDir,buildDir,dirIdentity(dev,ino),lockIdentity(dev,ino),profile,triple,cargoVersion,rustcCommit,evidenceLevel}, warnings[], notes[] }`；items 冻结不可改。
- **结果/历史**：`Outcome { item, state: Completed|Skipped|Blocked|Failed|Cancelled, reason, freed, quarantined }`；`Result.totals` 包含 processed/total/deletedCount/quarantinedCount(0 R1)/freed/deletedKnownBytes/observedDiskDelta/skippedCount/failedCount/skippedBytes/failedBytes/quarantinedBytes；历史记录 `kind/scope/items/freed/quarantined/status/detail/outcomes` 与结果同源；R1 无隔离表写入（后续阶段再加）。
- **空间统计**：七类口径 Logical/Allocated/UniqueAllocated/EstimatedReclaimable/SelectedSize/QuarantinedSize/ActuallyFreed 保持；项目 total=source+build+deps+other；Worktree total=build+source+other；应用 total=bundle+confirmedAssoc；APFS 共享无法精确时标未知/估算；同一对象只计一次。
- **保护模型**：内置不可删 + 用户保护项（路径/模式/应用/项目）；执行前复核重跑；`.env` 等命中后阻止 Worktree 移除且无隔离路径。
