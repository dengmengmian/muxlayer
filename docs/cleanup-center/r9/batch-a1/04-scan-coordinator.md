# 04 统一 Scan Coordinator（Batch A.1）

文件：`src-tauri/src/cleanup/unified.rs`

## 状态机

- 全局：`running → completed | partial | cancelled | failed`；阶段 `preparing → indexing → modules → done`。
- 模块：`pending | running | done | failed | cancelled | skipped`。
- 终态判定：
  - `failed`：索引同步失败（非取消）。
  - `cancelled`：取消标志或取消请求；先向所有运行中模块广播取消，最多等待 2s 让 worker 停止，再标记未完成模块 `cancelled`。
  - `partial`：任一模块非 completed/cancelled 失败，或 coverage 存在 `coverage_state = partial/cancelled`（`PARTIAL_COVERAGE` / `MODULE_FAILED`）。
  - `completed`：全部模块完成且覆盖完整。
- 迟到任务隔离：`update_unified` 以 `job_id` 为准；新任务注册时清空 cancel map；旧任务状态更新不会覆盖新任务。

## 调度

1. `sync_index_for_scope`（单次原生枚举，详见 09）。
2. 无变化快速路径：`mode=incremental && changed=false && 模块缓存全部可用（scope/generation/结果匹配）` → 5 个模块直接 `skipped`，不重扫，直接 `completed`。`modulesSkippedUnchanged=true`。
3. 并发模块：`disk`、`dev`、`smart` 同时启动；`disk` 终态后启动 `large`、`dupes`（复用 disk 共享快照；disk 失败时二者回退独立扫描并在模块状态中如实反映）。
4. 轮询间隔 100ms；每个模块进入终态立即写入 `modules[name]`，前端据此刷新对应页面（R9-045）。
5. 范围绑定：`start_scan_with_resolved` / `start_smart_scan_scoped` 将协调器解析出的 roots 与 exclusions 传入 dev/smart，避免读取旧保存 scope 或漏掉排除规则（R9-038）。

## Single-flight 与范围

- 运行中同范围请求直接返回当前任务（不重复启动）。
- 运行中不同范围请求返回 `CLEANUP_SCAN_IN_PROGRESS`（“另一个范围的扫描正在进行中”），不会错误共享结果。
- 处于取消过程中的任务：新请求最多等待 2.5s 让旧任务收尾后启动新任务（“取消后立即重扫”）。
- 清理执行中（`op_running`）拒绝扫描。

## 取消语义

- `cancel_unified_scan`：设置任务 `cancel_requested`、置位 cancel flag、同时通知 disk/large/dupes/smart 模块取消。
- 索引枚举/增量在批次边界检查 cancel；取消时回滚当前事务（已提交的 staging 分块不可见，旧 generation 保持有效）。
- 模块取消等待上限 2s；实际停止延迟未在真实 Desktop 测量。

## 诊断指标

`UnifiedStatus.metrics`（`ScanMetrics`）：`scopeFingerprint`、`scanMode`、`indexElapsedMs`、`directoriesEnumerated`、`filesObserved`、`uniqueFileObjects`、`metadataBackfills`、`bulkFallbackDirs`、`duplicateDirectoryVisits`、`indexErrors`、`indexBytes`、`externalSubprocessCount`、`modulesSkippedUnchanged`、`phaseMs`。
覆盖记录：`UnifiedStatus.coverage[]`（每个 root 的 `CoverageRecord`）。

## 已知限制

- 首次全盘索引构建完成前没有可展示的持久化中间结果（枚举未分阶段发布），首批结果延迟受最快完成的模块/索引提交时间约束。
- 有变化的增量扫描仍会重跑各模块（见 10）。
- 旧模块内部任务槽与单飞由各模块自身维护，协调器仅消费其状态。
