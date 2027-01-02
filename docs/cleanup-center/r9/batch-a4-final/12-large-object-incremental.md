# F3.3 Large 文件对象级增量

## 实现
- `crates/muxlayer-index/src/query.rs::lookup_large_object`：按已解析范围 root + 绝对路径，通过索引目录表定位父目录（含快照兼容目录 flags：隐藏/跳过目录/包/git 继承，重算 `.git` 标记），查询目录项与 file_object，返回逻辑/分配大小、mtime、dev/ino、nlink、dataless、in_repo；不访问文件系统、不遍历全表。
- `crates/muxlayer-cleanup/src/large.rs::large_file_from_object_metadata`：与完整快照路径共用 `classify_large` 保护/标签规则，构造同样的 `LargeFile`。
- `src-tauri/src/cleanup/largej.rs`：
  - 新增 `start_large_scan_from_inventory_with_changes(..., Option<ChangeSet>)`；coordinator `unified.rs` 在 clean incremental sync 时把 `effective_changes` 传给 Large。
  - `LargeScanCache` 记录 `index_generation`；只有当缓存的 scope/阈值/protection_revision/configuration_revision/options 完全匹配、结果 completed 且未 truncated、changeset 非 truncated、`cached.index_generation == changes.previous_generation` 时尝试增量。
  - `apply_incremental_large` 仅对纯 `file` 级 added/updated/removed 生效：按路径移除旧候选、重新从索引查询新对象、按阈值/排除/保护/硬链接规则加入，排序并生成与 full 一致的 `LargeScanResult`；`ScanCounters` 记录 `objects_updated` / `objects_reused` / `incremental_refresh_count=1` / `snapshot_reuse_reason="object_incremental_changes"`，`full_rescan_count=0`。
  - 任何不确定情况一律回退完整快照派生：truncated、目录/符号链接等非文件条目、invalidated_subtrees、同路径重复变更、旧/新 nlink>1（硬链接别名计数）、dataless/云端占位（错误计数需精确）、索引缺失/查询失败、新对象无法解释、超过 MAX_LARGE_CANDIDATES。
- `ScanCounters` 新增 `objects_updated` / `objects_reused`（serde default，向后兼容）。

## 验证
新增 `src-tauri/tests/cleanup_r9_a4_large_incremental_test.rs`（真实 coordinator + SQLite 索引 + 三份 >1MB 真实文件）：
- 首扫 3 个 large 文件；
- 修改 1 个（1.5MB→2MB）、新增 1 个、删除 1 个，经过 FSEvents 等待与显式增量索引刷新；
- 第二次协调器扫描后断言：`snapshot_reuse_reason=object_incremental_changes`、`full_rescan_count=0`、`incremental_refresh_count=1`、`objects_updated=3`、`objects_reused>=1`、`total_found=3`、文件大小/路径正确；
- 用全新 manager + 全新 appdata 完整扫描对比：路径/大小/保护状态逐对象一致。
- 结果：1 passed。

## 性能观测（Release controlled benchmark）
- 单大文件变化：`total_ms=159ms`、`scan_wall_ms=145ms`（v2 对照 208ms）。
- 其余模块：dev `unaffected_by_changes` skipped；large 由增量更新完成。
- 历史记录仍保留于单大文件场景：`module_reuse_reasons` 会显示 large `affected_by_changes`（模块被启动）但内部对象级增量完成，不重建全量快照。

## 限制
- 目录树变化、硬链接/Clone 关系变化、云端占位、ChangeSet 截断仍回退到全量快照派生（结果正确性优先，未做对象级处理）。
- Large 结果仍来自 `SharedScanSnapshot` 的首次构建；本次只解决受影响时的对象级更新，不等于 Disk/Shared 完整树退役。
