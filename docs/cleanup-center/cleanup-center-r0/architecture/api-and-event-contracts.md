# 前后端接口与事件契约（API & Event Contracts）

> 范式对齐 MuxLayer：`#[tauri::command]` + `#[specta::specta]` + `collect_commands!` → `src/lib/bindings.ts` 自动生成（手写前端类型禁止重复定义，可在 `src/lib/cleanupApi.ts` 做领域封装，参照 `src/lib/networkApi.ts`）；事件用 `tauri_specta::Event` + `collect_events!`，命名规则 Rust PascalCase → 前端 `events.camelCase.listen` / 事件名 kebab-case；错误统一 `Result<T, AppError>`，新增清理错误码常量放在 `errors` 模块（沿用 174 个错误码的既有风格）。所有命令在 `src-tauri/src/app/commands/cleanup.rs`（或 `cleanup/` 子模块 re-export 到 commands），由 `src-tauri/src/cleanup/manager.rs` 处理逻辑。

## 1. R1 命令（最小闭环：统一扫描 → 计划 → 执行 → 报告 → 历史；具体规则在 R1 任务清单中定义）

| 命令 | 请求（TS 视角） | 响应 | 说明 |
| --- | --- | --- | --- |
| `cleanup_scan_start` | `{ request: ScanRequest }` | `{ scanId: string }` | 单飞：已有活跃扫描 → `CLEANUP_SCAN_IN_PROGRESS`（或先 `cleanup_scan_cancel`）；根必须绝对路径且存在；会合并父子根、应用保护策略；立即返回，进度走事件 |
| `cleanup_scan_cancel` | `{ scanId: string }` | `void` | 协作取消；状态转 `Cancelled` 并发 `CleanupScanFinished` |
| `cleanup_scan_status` | `{ scanId: string }` | `ScanStatusView` | 页面刷新/重进时恢复状态（`Running/Completed/Cancelled/Failed` + 进度快照） |
| `cleanup_scan_items` | `{ scanId, filter?, sort?, cursor?, limit? }` | `{ items: CleanupItemView[], nextCursor?: string, total?: number }` | 分页 ≤200 行/页；`filter`: `group`（recommended/review/...）、`tier`、`query`；`sort`: `size_desc`（默认）/`tier` |
| `cleanup_plan_create` | `{ scanId, itemIds: string[], includeQuarantineRestore?: boolean }` | `PlanView` | 仅基于当前有效（未过期代次）扫描结果；校验每项仍允许执行（如 admin 项 → 拒绝并给 `CLEANUP_ITEM_NOT_EXECUTABLE`）；`confirmToken` 在 `PlanView` 中返回但前端**不渲染**、不写日志；TTL 10 分钟 |
| `cleanup_plan_execute` | `{ planId, confirmToken }` | `{ started: true }` | 校验 token/CAS 状态；启动后台执行；立即返回；进度/结果由事件通知；重复调用 → `CLEANUP_PLAN_ALREADY_STARTED` 或 `PLAN_EXPIRED` |
| `cleanup_report_get` | `{ planId }` | `CleanupReportView` | 报告（逐项结果 + 汇总 + 卷变化）；执行完成后也写入历史 |
| `cleanup_history_list` | `{ cursor?, limit? }` | `{ items: HistorySummaryView[], nextCursor? }` | 按 `started_at` 倒序 |
| `cleanup_history_detail` | `{ historyId }` | `{ summary: HistorySummaryView, items: HistoryItemView[] }` | 分页 ≤200 |
| `cleanup_settings_get` | — | `CleanupSettingsView` | 设置读取（含保护规则摘要、隔离区占用、权限状态） |
| `cleanup_settings_set` | `{ key, value }` | `CleanupSettingsView` | 只允许白名单 key（见 `data-model.md` §3） |
| `cleanup_protections_list` | — | `ProtectionView[]` | 用户保护项 + 内置保护摘要 |
| `cleanup_protections_add` | `{ kind, value, note? }` | `ProtectionView` | 校验 kind/value；路径规范为绝对路径；只能增加保护 |
| `cleanup_protections_remove` | `{ id }` | `void` | 内置保护不可删除（`CLEANUP_PROTECTION_BUILTIN`） |
| `cleanup_pick_folder` | `{ title? }` | `{ path: Option<string> }` | 原生目录选择（macOS `NSOpenPanel`，仅目录，单/多选由参数决定）；无新插件权限 |
| `cleanup_quarantine_list` | `{ cursor?, limit? }` | `{ items: QuarantineEntryView[], totalBytes: number }` | 隔离区列表（含状态） |
| `cleanup_quarantine_restore` | `{ entryIds: string[], dryRun: boolean }` | `RestoreReportView` | 先 `dryRun` 预检冲突，再真恢复；原路径存在 → `RestoreConflict` 不覆盖 |
| `cleanup_quarantine_purge_plan` | `{ entryIds: string[] }` | `PlanView` | 清空隔离区也走计划 + 二次确认（复用执行器；`plan_specific.kind=quarantine_purge`） |
| `cleanup_open_in_finder` | `{ path: string }` | `void` | 复用现有 opener/自带校验：路径必须存在；仅展示，不删除 |
| `cleanup_reveal_in_finder` | `{ path: string }` | `void` | `NSWorkspace activateFileViewerSelectingURLs`（R2 可用） |
| `cleanup_permission_status` | — | `{ fullDiskAccess: "unknown" \| "granted" \| "denied", affectedSamples: string[] }` | 不主动探测 TCC 私有 API；通过扫描 `PermissionDenied` 样本 + 文档引导设置（R1 只展示扫描错误聚合；`granted` 判定不断言，除非实测可读） |

> R2+ 命令（不在 R1 实现，契约预留）：`cleanup_dev_scan_start`、`cleanup_rust_options(projectPath)`、`cleanup_worktree_list(repoPaths?)`、`cleanup_worktree_plan_remove(worktreePath, includeIgnoredQuarantine)`、`cleanup_worktree_plan_branch_delete(...)`、`cleanup_worktree_plan_prune(...)`、`cleanup_apps_list()`、`cleanup_app_detail(bundleId)`、`cleanup_app_plan_uninstall(...)`、`cleanup_leftovers_scan()`、`cleanup_disk_scan_start(root)`、`cleanup_large_files_scan(...)`、`cleanup_duplicate_scan_start(...)`、`cleanup_duplicate_verify(stage)`；每个都返回 `PlanView` 或分页视图，执行统一走 `cleanup_plan_execute`。

## 2. 事件契约

| Rust 事件 struct | 事件名（kebab） | 前端 | 载荷 | 频率 |
| --- | --- | --- | --- | --- |
| `CleanupScanProgress` | `cleanup-scan-progress` | `events.cleanupScanProgress` | `{ scanId, generation, phase, progressPct, entries, bytesSeen, permissionDenied, errorsTotal, elapsedMs }` | 节流 100ms；单条 < 2KB |
| `CleanupScanFinished` | `cleanup-scan-finished` | `events.cleanupScanFinished` | `{ scanId, generation, state: "completed" \| "cancelled" \| "failed", totalItems, totalBytes, incomplete, errorCode? }` | 每次扫描一次 |
| `CleanupPlanProgress` | `cleanup-plan-progress` | `events.cleanupPlanProgress` | `{ planId, doneItems, totalItems, freedBytes, quarantinedBytes, skippedItems, failedItems, currentRuleId? }` | 每项结束或 ≥100ms |
| `CleanupPlanFinished` | `cleanup-plan-finished` | `events.cleanupPlanFinished` | `{ planId, status: PlanState, freedBytes, quarantinedBytes, skippedBytes, failedBytes, volumeDeltaBytes? }` | 每次执行一次（崩溃后重启通过 `cleanup_report_get`/历史恢复） |
| `CleanupQuarantineChanged` | `cleanup-quarantine-changed` | `events.cleanupQuarantineChanged` | `{ totalBytes, entries }` | 隔离移动/恢复/清空后 |

- 事件只包含数字/ID/枚举，不含路径明细（隐私与体积）；UI 需要详情时 `cleanup_scan_items`/`cleanup_report_get` 拉取。
- 使用现有 `emit` 方式；前端 `listen` 的清理要在组件卸载/路由切换时取消（参照现有页面 `useEffect` 清理模式）。
- 多窗口：仅主窗口订阅清理事件（事件广播到所有 webview，但 pet/clipboard 窗口不注册监听即可；不额外定向 emit）。

## 3. 错误码（`src-tauri/src/errors` 新增常量；AppError= code + message + details? 对齐现有结构）

| code | 含义 / 用户文案（i18n key 由前端映射） |
| --- | --- |
| `CLEANUP_SCAN_IN_PROGRESS` | 已有扫描在运行，请先等待或取消 |
| `CLEANUP_SCAN_NOT_FOUND` / `CLEANUP_SCAN_EXPIRED` | 扫描结果不存在 / 已失效（代次变化或超时） |
| `CLEANUP_PLAN_NOT_FOUND` / `CLEANUP_PLAN_EXPIRED` | 计划不存在 / 已过期（需重新扫描） |
| `CLEANUP_PLAN_ALREADY_STARTED` / `CLEANUP_PLAN_BAD_TOKEN` | 计划已执行 / 确认凭据不匹配 |
| `CLEANUP_PLAN_ITEM_INVALID` | 所选项目已不允许执行（如状态变化/受限） |
| `CLEANUP_PATH_NOT_ALLOWED` / `CLEANUP_PATH_PROTECTED` | 路径不在允许根 / 命中保护策略 |
| `CLEANUP_PERMISSION_DENIED` | 权限不足（Blocked，未删除） |
| `CLEANUP_ADMIN_REQUIRED` | 需要管理员权限，本版本不支持自动提权 |
| `CLEANUP_VOLUME_UNSUPPORTED` | 网络卷/外置卷当前仅支持分析 |
| `CLEANUP_BUILD_IN_PROGRESS` | 目标目录正在构建（lock 被持有） |
| `CLEANUP_QUARANTINE_FULL` / `CLEANUP_QUARANTINE_UNAVAILABLE` | 隔离区不可用（R1 同卷 rename 不受此限，用于未来/异常） |
| `CLEANUP_RESTORE_CONFLICT` | 原路径已存在，未覆盖 |
| `CLEANUP_HISTORY_CORRUPT` | 历史/隔离记录不一致（RecoveryRequired） |
| `CLEANUP_INTERNAL` | 内部错误（不泄露路径以外的内部细节；不包含栈/原始系统错误全文，系统错误归入可读 message） |

- 每条 `ItemOutcome.error_message` 为用户可读文案（由后端把 `io::Error`/git stderr 转成分类+简短原因，保留 path 但截断长度 ≤ 512 字符）；原始错误只写 tracing 日志（不写用户文件清单到日志）。
- 破坏性操作前必须校验 `confirmToken`（随机 32 hex，由 `getrandom`/`rand` 生成，计划创建时生成、10 分钟失效、执行一次后清除）；token 只存在于 `PlanView` 供前端传递给 execute，**不得**返回给任何 MCP/模型接口（R1 无 MCP）。

## 4. ScanRequest / 视图类型（关键字段）

```ts
interface ScanRequest {
  roots: string[];                // 绝对路径；R1 仅开发清理传用户配置开发根（后端校验）；R1 不提供智能清理/全盘根
  profile: "smart" | "developer" | "disk" | "large_files" | "duplicates" | "custom";
  maxDepth?: number;
  sameFileSystem: boolean;
  includeHidden: boolean;
  thresholds?: { largeFileMb?: number; duplicateMinSizeMb?: number };
}
interface CleanupItemView {
  id: string; ruleId: string; tier: "A"|"B"|"C"|"D"|"E"|"F"; evidence: string; confidence: "certain"|"likely"|"heuristic"|"unknown";
  titleKey: string; reasonKey: string; impactKey?: string;
  path: string; displayPath: string;   // ~ 缩写后（仅展示）
  logicalBytes: number; allocatedBytes: number; reclaimableEstBytes: number; sharedHardlinkBytes: number; cloneUncertain: boolean;
  defaultSelected: boolean; batchAllowed: boolean; action: string; recoverable: boolean;
  selected?: boolean;                  // 由后端根据 defaultSelected + 范围规则计算
}
interface PlanView {
  id: string; createdAtMs: number; expiresAtMs: number; confirmToken: string;
  items: PlanItemView[]; totals: { freedBytes: number; quarantinedBytes: number; trashBytes: number; itemCount: number };
  warnings: string[];                  // 如“含 APFS 克隆估算”“含需确认项”
}
```
- 前端 `src/lib/cleanupApi.ts` 封装 `commands.cleanupScanStart(...)` 并做参数校验（如 roots 非空、limit 钳制 1–200）；不手写重复类型，从 `bindings.ts` 导入。
- UI 不直接拼后端错误文案：统一 `t("cleanup.error." + err.code, err.message)` 兜底。

## 5. 权限与安全约束（接口层）

1. 任何命令都不接受任意「删除路径」作为直接参数：删除只能由 `cleanup_plan_create`（基于扫描结果 + 规则引擎）→ `cleanup_plan_execute` 触发；`cleanup_quarantine_restore` 只接受隔离区 entry id（路径由 DB 读并 containment 校验）。
2. `cleanup_open_in_finder` / `cleanup_reveal_in_finder` 仅作展示，拒绝含 NUL/相对路径；不执行 shell。
3. 不在 `cleanup_scan_start` 里直接读文件内容（仅元数据）；重复文件阶段读内容仅在用户选择「重复文件」profile 且仅对候选组读取（R5）。
4. 所有命令无 root；任何 `admin_required` 情况返回 `CLEANUP_ADMIN_REQUIRED` 并在 UI 显示说明，不弹授权框。
5. 命令不写 `info`/`warn` 级完整路径日志（仅 debug 级 tracing 且开发构建启用；生产默认不落盘文件清单）。

## R0.1 契约修订（R1 权威子集）

> 本文件旧「R1 命令」按 R0 口径（含智能清理 `$TMPDIR`/日志及隔离区）列出；R0.1 起 R1 命令以本节为准，旧清单作为后续阶段契约参考。R1 不注册/不暴露未实现命令与事件（D10）。

- **R1 命令**：`cleanup_dev_roots_get/set`；`cleanup_settings_get/set`；`cleanup_protections_list/add/remove`；`cleanup_scan_start(request)`（仅 `profile="dev"`，扫描用户配置开发根，忽略客户端任意 roots）；`cleanup_scan_cancel/status`；`cleanup_rust_probe(projectId)`（返回场景/目录/行/锁状态）；`cleanup_plan_create({ scanId|probeId, itemIds: string[] })`（**空选择 → `EMPTY_SELECTION` 拒绝**；仅允许候选且仍满足保护/锁条件的 id；返回不可变快照 `PlanView`，含 `items[]`、`expiresAt`、`selectorSnapshot`、`meta{scenario,targetDir,buildDir,dirIdentity,lockIdentity}`、`confirmToken`）；`cleanup_plan_execute({ planId, confirmToken })`（复核只跳过/缩小；`PLAN_EXPIRED`/`PLAN_ALREADY_EXECUTED`/`BUILD_IN_PROGRESS`/`BUILD_STATE_UNKNOWN`/`PROTECTED` 等错误码；全局执行互斥）；`cleanup_history_list/get`；`cleanup_reveal_in_finder(path)`（受允许根限制）；`cleanup_pick_folder()`（若实现，按 D11 最小平台封装；否则文本输入 + 路径校验）。
- **R1 事件**：`cleanup://scan-progress`（jobId、代次、阶段、已处理条目、当前候选、权限计数；节流 ≤10Hz）、`cleanup://scan-done`（jobId、代次、结果摘要/取消/错误）、`cleanup://plan-progress`（planId、逐项进度/已完成/失败）、`cleanup://plan-done`（planId、Result）；取消后不再发事件；前端以 `status` 查询兜底。
- **不存在的 R1 契约**：`cleanup_smart_*`、`cleanup_apps_*`、`cleanup_quarantine_*`、`cleanup_worktree_remove/prune/branch_delete`、`cleanup_disk_*`（全盘）、`cleanup_mcp_*`。
- **计划/执行一致性**：`plan_create` 后端重新校验 eligible（UI 选择仅意图）；`plan.items` 在创建时冻结；执行/结果/历史只引用快照；确认 token 不暴露给模型/MCP（R1 无 MCP）；重复 `execute` 返回已执行不重复。
- **错误码（R1 最小集）**：`EMPTY_SELECTION`、`PLAN_EXPIRED`、`PLAN_ALREADY_EXECUTED`、`CLEANUP_PLAN_ALREADY_STARTED`、`SCAN_CANCELLED`、`CLEANUP_PLAN_INVALID_ITEM`、`PROTECTED`、`BUILD_IN_PROGRESS`、`BUILD_STATE_UNKNOWN`、`DIR_CHANGED`、`PERMISSION_DENIED`、`NOT_FOUND`、`INVALID_INPUT`、`INTERNAL`；错误信息用户可读，不返回堆栈，技术详情单独字段。
