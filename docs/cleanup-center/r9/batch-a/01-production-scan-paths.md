# 01 生产扫描路径与统一接入现状（Batch A 实测源码）

## 1. 修改后的统一调用链

```text
OverviewPage / CleanupLayout
  → useCleanupScan.startFullScan()                     (src/store/cleanupScan.ts)
  → cleanup_unified_scan_start (Tauri command)         (src-tauri/src/cleanup/commands.rs)
  → unified::start_unified_scan → run_coordinator      (src-tauri/src/cleanup/unified.rs)
      ├─ 1. index sync: sync_scope → build_full_index / incremental
      │      └─ muxlayer-cleanup::inventory (getattrlistbulk 并行 / Windows native)
      │      └─ muxlayer-index::writer (SQLite WAL 单事务 generation)
      ├─ 2. diskj::start_disk_scan(scope)              (现有 disk 扫描，产出共享快照)
      ├─ 3. largej::start_large_scan (复用 disk 快照)
      ├─ 4. dupesj::start_dupes_scan (复用 disk 快照)
      ├─ 5. manager.start_scan() (dev 扫描：discovery + 并行 sizing + cargo/git)
      └─ 6. smart_api::start_smart_scan
  ← cleanup_unified_scan_status (小状态 JSON 轮询) / cleanup_unified_scan_cancel
```

前端不再存在 `diskStart → largeStart → dupesStart → devStart → smartStart` 五点串行编排；
`src/store/cleanupScan.ts` 只发起一次后端请求并轮询小状态。

## 2. 当前生产路径矩阵（如实）

| 功能 | 当前入口 | 枚举方式 | 支持取消 | 并行 | 数据来源 | 是否重复遍历 |
|---|---|---|---|---|---|---|
| 概览完整扫描 | `cleanupScan.ts → cleanup_unified_scan_start` | index：getattrlistbulk 并行；disk：read_dir+lstat 单线程；dev：walkdir discovery + inventory sizing；smart：inventory polled parallel | 是（统一 cancel flag，传递给 index/disk/dev/smart） | index 8 线程有界；dev sizing 2×(total/2) 有界 | index + 各模块 | **是**：index / disk / dev discovery / smart 仍分别遍历（未达到 ≤1.2× 目标） |
| 智能清理 | `start_smart_scan → scan_smart_cancellable` | `summarize_dir_cancellable_fast`（取消时仍并行，polled 取消） | 是 | 每目录有界并行（≤4） | 直接文件系统 | 与 index/disk 不共享 |
| 开发项目 | `manager.start_scan → scan` | Phase1 walkdir；Phase2 workspace 根优先 cargo metadata 复用；Phase4 inventory 并行 sizing | 是 | discovery 单线程；metadata 2；sizing 2 外层 × 内层预算；worktree 3 | 文件系统 + 子进程 | sizing 与 discovery 为两遍（原结构未重写） |
| 开发项目局部刷新 | `manager.refresh_json(Project/Repo/Root/Global)` | 原有局部重扫 | 是 | 原有 | 文件系统 | 局部范围，可接受 |
| 开发目录统计 | `rules::inspect_path → summarize_dir_cancellable_fast` | native 并行（取消回调不再退回串行） | 是 | 是 | 文件系统 | 按路径 |
| 全局缓存 | `scan_global_caches_cancellable` | `summarize_dir_cancellable_fast` | 是 | 是 | 文件系统 + 工具版本探针 | 按缓存路径 |
| 磁盘分析 | `cleanup_disk_scan_start` | `disk.rs` read_dir+lstat 递归（未替换） | 是 | 否（单线程） | 文件系统 | 与 index 重复 |
| 大文件 | `cleanup_large_scan_start` | 优先复用 disk 共享快照；无快照时独立枚举 | 是 | 原有 | disk 共享快照 | 正常复用时无额外遍历 |
| 重复文件候选 | `cleanup_dupes_scan_start` | 优先复用 disk 共享快照；无快照时独立枚举 | 是 | 原有哈希并行 | disk 共享快照 | 正常复用时无额外遍历 |
| 目录下钻 | `cleanup_disk_node` | 内存 DiskNode | — | — | disk 快照 | 无 |
| 历史快照恢复 | `restore_persisted_snapshot` | SQLite JSON 展示快照 | — | — | 旧快照 | 无 |
| 清理后刷新 | `fileplans` / `manager.mark_dev_stale` | bump generation；重新扫描/刷新 | — | — | 模块状态 | 既有逻辑未改 |
| 监督/索引查询 | `cleanup_index_*` | WAL 只读连接，分页/聚合 | — | — | 持久索引 | 无 |

## 3. 取消并行修复证据（A0/A3）

- 修改前：`summarize_dir_cancellable_fast(path, Some(cancel))` 直接走 `walk_inventory_serial`。
- 修改后：同一带取消入口走 `walk_inventory_polled`（主线程每 5ms 轮询非 Sync 取消回调并置原子标志，worker 检查标志，取消唤醒队列），不降级为串行。
- 真实目录对照（`~/Develop/app`，只读，633,776 文件，同一 release 构建，同范围）：
  - 串行 `summarize_dir_cancellable`（旧语义基线）：15,657 ms，RSS 41.8 MB
  - 带取消并行 `summarize_dir_cancellable_fast(Some(..))`：4,590 ms，RSS 55.3 MB，文件数与 allocated 字节完全一致（106,773,217,280 B），同一 permission denied 错误样本。
- 取消单元测试：`inventory_serial_parallel_and_bulk_agree_on_fixture`、`parallel_walk_respects_cancellation`、`cancellable_fast_uses_parallel_walk_and_cancels`。
