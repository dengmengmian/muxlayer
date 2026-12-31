# 12 扫描范围、排除规则与覆盖记录（Batch A.1）

## 范围与排除

- 默认范围：`ScanScope::entireMac()` → `ResolvedScope`（Batch A 既有）。
- 排除来源：`ResolvedScope.exclusions`（保护策略 exclude + 用户 scope exclusions）。`scope_spec_for` 以 `resolved.fingerprint + root` 派生 scope fingerprint；fingerprint 包含 roots 与 exclusions，因此排除规则变化会生成新 scope，旧 scope 由 `prune_stale_scopes` → `delete_scope_data` 清理（含 storage_key 解析）。
- 贯穿点（R9-038）：
  - 索引全量构建：skip 闭包跳过排除子树，`CoverageRecord.excluded_count` 计数；
  - 增量刷新：`SyncRequest.exclude_paths` 过滤 dirty 路径并在 refresh 内部防重入；
  - watcher 事件：`RootWatcher.exclude_paths` 在 `dirty_from_batch` 与监视线程中过滤，排除目录事件不触发内容扫描；
  - disk/large/dupes：沿用 resolved.exclusions；
  - dev：`CleanupManager::start_scan_with_resolved` 使用协调器 resolved 的 roots 与 exclusions 合并规则；
  - smart：`start_smart_scan_scoped` 使用 `scope_api::policy_with_scope` 注入放大后的保护策略。
- 测试：`exclusions_apply_to_full_and_incremental_index_sync`（Tauri 层真实 FSEvents + 增量）、`excluded_paths_are_not_indexed_or_reintroduced_by_incremental`（索引层）。

## CoverageRecord（R9-040）

字段：`requestedScope, scopeKind, effectiveRoots, completedRoots, partialRoots, volumeIds, exclusions, enumeratedDirectories, observedEntries, observedFiles, uniqueFileObjects, observedSymlinks, observedOther, permissionDenied, metadataFailed, enumerationFailed, excludedCount, protectedCount(=0，保护策略在清理资格阶段), cloudPlaceholderCount, unsupportedCount, unknownCount, duplicateDirsSkipped, bulkFallbackDirs, coverageState(complete|partial|cancelled), partialReasons, errorSamples(≤8, 截断 512 字符)`。

- 存储：`index_generations.coverage_json`，与 generation 同事务提交；`uniqueFileObjects` 在 Accounting 完成后回填。
- walker 级错误（例如 root 无法打开、sink 尚未建立）会通过 `walk.errors > recorded` 兜底标记 partial，避免假完整。
- 协调器把 coverage `partial/cancelled` 映射为任务 `partial`（前端不提升为 completed）。
- 限制：错误样本有限且本地保存（不进入提交物）；`protectedCount` 未在扫描层统计。

## 多 Scope 汇总（R9-042）

- `query::canonical_scopes`：按路径组件数排序，仅保留最外层根；同一根多 fingerprint 取最新更新的一个。`/Users` 不会吞掉 `/Users2`。
- `index_status` 列出全部 scope 并标注 `includedInTotal`；`index_summary` 与状态 summary 仅累加 canonical 集合。
- 同一 resolved scope 内嵌套 roots 在构建前由 `outermost_roots` 折叠。
- 限制：非同根但物理共享同一 inode（跨 scope 硬链接）仍可能被各自 scope 计入；跨 scope 物理去重未做。
- 测试：`canonical_scopes_deduplicates_nested_roots`（索引层）、`overlapping_scopes_are_not_double_counted`（Tauri 层）。
