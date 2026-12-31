# 共享扫描架构、缓存与增量刷新

## 1. 架构流水线

```
Frontend ScanScope draft/selection
  → Tauri scope_resolve / scope_set (backend authoritative validation)
  → ResolvedScope (roots, volume ids, exclusions, fingerprint, warnings)
  → JobSlot single-flight + generation fence
  → Filesystem traversal (disk.rs, single read_dir + metadata per directory)
       ├─ Disk navigation tree (Arc<DiskScanSnapshot>, bounded node cap)
       └─ Shared ScanSnapshot (compact dir/file metadata >= 256 KiB floor)
  → Module derivation from snapshot:
       ├─ large::scan_large_from_snapshot (zero dir enumeration / zero metadata stat)
       └─ dupes::scan_duplicates_from_snapshot (zero dir enumeration; local fingerprint/hash/byte compare)
  → Plan validation & execution-time revalidation (protection + identity)
```

模块保留各自业务语义（保护规则、阈值、分组、清理计划），共享的是遍历、元数据、快照与覆盖计数。

## 2. 快照格式与内存控制

- `SnapDir`：完整路径只在目录级保存一次；字段含 parent/rootIndex/flags/mtime/dev/ino/removed。
- `SnapFile`：目录索引 `dir` + 文件名 + size/allocated/mtime/ctime/dev/ino/nlink/flags，不重复绝对路径；`file_path` 按需拼接。
- 记录下限 `SNAPSHOT_MIN_RECORD_BYTES = 256 KiB`：小于下限的文件不进入快照但计入 counters/coverage；调用方阈值低于下限时返回 `SNAPSHOT_COVERAGE_INSUFFICIENT` 并直接扫描（在 counters.snapshotReuseReason 与 UI 覆盖报告中披露）。
- 目录标志：隐藏、包、node_modules/.git/target 等开发缓存、Home Library 高噪声子目录、包、含 `.git`；文件标志：dataless、hidden。派生模块错误跳过，不伪称全覆盖。
- 快照最多 4,000,000 文件记录保护；`ScanSnapshot.meta` 保存完整覆盖与权限样本、denied_samples（≤100）用于校验。
- 共享快照以 `Arc<SharedScanSnapshot>` 存在 `CleanupShared`；磁盘结果 `Arc<DiskScanSnapshot>`；扫描开始清旧结果与共享快照，避免重扫期间同时持有两棵大树；任务完成以 move 而非 clone 存入 Arc。

## 3. 跨模块复用与失效

`reusable_snapshot(shared, resolved, generation, min_size_bytes)`：

1. 无快照 → `NO_SNAPSHOT`；
2. `min_recorded_size_bytes > min_size_bytes` → `SNAPSHOT_COVERAGE_INSUFFICIENT`；
3. `validate_snapshot`：state 必须 `completed`；cancel/truncated/special/failed partial 拒绝；scope fingerprint、generation、roots、volume ids 必须一致；clipboard 根目录必须仍存在可读；denied_samples 中目录若变为可读则 `PERMISSION_CHANGED`；权限受限/IO partial 可复用但保留其部分覆盖。

失效触发：`scope_set` 保存新 scope、exclusion 增删改变 fingerprint、清理/恢复等操作 bump generation、刷新子树清空共享快照、root 变更/卷拔出。缓存只用于分析展示与减少 I/O，**永不作为删除授权**；执行期重新保护校验/身份校验/完整哈希。

## 4. 增量刷新

`snapshot::incremental_refresh` 支持目录级刷新：

- 目录 mtime 变化 → 重新枚举该目录（含新增目录递归遍历），计算 added/removed/updated 文件与目录计数；
- mtime 未变目录 → 对该目录已记录文件逐个 `symlink_metadata` 重新统计（不重新 read_dir）；
- 缺失文件/目录移除；排除项变更重新过滤；输出 `IncrementalRefreshStats` 与 version 递增；
- 仅验证元数据，不保证内容未改（文档明确）；执行清理前仍会复核身份与内容。
- 已实现 `incremental_refresh_scope` IPC，并返回覆盖/版本统计；旧 disk `refresh_disk_subtree` 保留用于树节点局部刷新。

## 5. 并发、取消与结果隔离

- 每模块 JobSlot 单任务；`try_begin` 防止并发重复扫描；`request_cancel` 原子标志；遍历每 entry、指纹/哈希每读写块检查取消；取消后保留部分结果并明确 cancelled/partial。
- 取消与结果代际：JobSlot 记录 generation/scanId；旧 generation 结果标记 stale，不可创建清理计划；状态查询不持全局锁，不克隆整棵树（`disk_node`/`disk_state` 用 Arc 与分页视图）。
- 磁盘 overview 外部卷 statvfs 有 8s TTL 缓存；挂载表 1.5s TTL。
- Progress 节流（100ms 或每 4096 entries/256 files）避免事件风暴。

## 6. 可验证复用计数

`ScanCounters`/coverage 记录：directoriesEnumerated、filesEnumerated、metadataLookups、cacheHits、cacheMisses、bytesRead、hashBytesRead、snapshotReused、snapshotReuseReason、elapsedMs。R7 验收脚本核验：

- R7-SCOPE：大文件/重复文件复用磁盘快照标签、不重复枚举；
- R7-PERF：30k 数据盘扫描后大文件复用 ≤1s、重复文件复用 ≤3s，测量 `large_reuse`/`dupes_reuse` 与 `snapshot_reused`；
- 真实 Mac 全盘：磁盘扫描后大文件/重复文件默认阈值（100MB/4MB）复用 ≥256KiB 快照，不重新枚举真实 2.5M 文件（见 15-real-mac-full-disk.md 最终实测）。
