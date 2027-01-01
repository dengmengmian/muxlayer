# 01 生产路径与真实基线（Batch A.1）

## 1. 当前调用图（修改后）

```text
Cleanup Center (React)
  → useCleanupScan.startFullScan()                  src/store/cleanupScan.ts
  → cleanup_unified_scan_start (Tauri IPC)          src-tauri/src/cleanup/commands.rs
  → unified::start_unified_scan → run_coordinator   src-tauri/src/cleanup/unified.rs
      ├─ 1. sync_index_for_scope
      │      ├─ ensure_watcher (FSEvents / WindowsChangeWatcher)
      │      ├─ sync_scope → build_full_index_with_coverage / incremental refresh
      │      │     └─ muxlayer-cleanup::inventory (getattrlistbulk 并行 / Windows native)
      │      │     └─ muxlayer-index::writer (staging key + 分块提交)
      │      └─ prune_stale_scopes（排除/配置变化后旧 scope 清理）
      ├─ 2a. 无变化快速路径：incremental && changed=false && 模块缓存全部可用
      │        → 模块全部 skipped，直接 completed（不重扫）
      ├─ 2b. 并发模块：
      │      ├─ disk   (diskj::start_disk_scan，产出共享快照)
      │      ├─ dev    (manager.start_scan_with_resolved)
      │      ├─ smart  (smart_api::start_smart_scan_scoped)
      │      └─ disk 终态后启动：
      │            ├─ large (largej::start_large_scan，复用 disk 共享快照)
      │            └─ dupes (dupesj::start_dupes_scan，复用 disk 共享快照)
      └─ finalize: completed | partial | cancelled | failed
  ← status 轮询（300ms）/ 模块 done 逐个刷新视图 / cancel 统一取消
```

## 2. 生产路径矩阵（修改后，如实）

| 路径 | 数据来源 | 再次枚举目录 | 重复读元数据 | 可复用 | 安全性复核 |
|---|---|---|---|---|---|
| 持久索引（`sync_scope`） | 原生 inventory | 1 次基础枚举 | 原生位图；缺位补查/降级计数进入 metrics | 唯一共享事实源 | — |
| 磁盘分析（`diskj`） | `disk::scan_disk_scope` | **是**（read_dir+lstat 全量） | 是 | 否（仍独立，本期未改造） | 只读 |
| 大文件（`largej`） | disk 共享 `ScanSnapshot` | 否（快照复用成功时） | 否 | 是 | 保护策略重新评估 |
| 重复文件（`dupesj`） | disk 共享 `ScanSnapshot` | 否（候选） | 否 | 是 | 内容哈希确认 + 计划复核 |
| 开发项目（`manager`） | 文件系统 + 子进程 | **是**（discovery + sizing） | 是 | sizing 走 inventory | 执行前复核/Git tracked |
| 智能清理（`smart`） | 规则目录遍历 | **是**（规则定向遍历） | 是 | 否 | 规则 + 保护策略 |
| 应用关联 | 已安装应用扫描 | 独立（非本批次范围） | — | — | 只读 |
| 索引查询/分页 | SQLite WAL 只读连接 | 否 | 否 | 是 | 只读展示，不授权清理 |

**基础枚举倍率**：整盘/主要范围仍约 2×（索引 + disk）加 dev/smart 的定向遍历，**未达到 ≤1.2× 目标**；本批次未将 disk/dev/smart 改成由统一 Inventory/Index 派生。

## 3. 诊断指标（生产路径可观测）

`UnifiedStatus.metrics`（`ScanMetrics`）在每次统一扫描记录：

- `scopeFingerprint`、`scanMode`（full/incremental）
- `indexElapsedMs`、`directoriesEnumerated`、`filesObserved`（walk entries）、`uniqueFileObjects`
- `metadataBackfills`、`bulkFallbackDirs`、`duplicateDirectoryVisits`、`indexErrors`、`indexBytes`
- `externalSubprocessCount`（`muxlayer_cleanup::proc::commands_executed()` 前后差）
- `modulesSkippedUnchanged`、`phaseMs`（indexing / modules）

真实 HOME 与整盘的完整 metrics 需真实 Desktop / Tauri 运行时采集（本批次仅通过测试验证字段填充，未在 GUI 采集）。

## 4. 修改前基线（引用 Batch A，实测）

| 指标 | 数值 | 来源 |
|---|---:|---|
| HOME 开发扫描 | 39.91 s / RSS 200 MB | Batch A（本轮未改 dev 代码路径） |
| HOME 开发子进程 | 555（cargo metadata 49） | Batch A |
| HOME 索引构建 | 73.3 s / 2.44M 项 / 1.05 GB | Batch A |
| 整盘 `/` 索引构建 | 147.7 s / 3.40M 项 / 1.55 GB | Batch A |
| SQLite 合成 100k/1M/5M 写入总耗时 | 1.74 s / 17.64 s / 105.33 s | Batch A |
| 5M 数据库 / WAL 峰值 | 2.19 GB / 2.09 GB | Batch A |
| 5M 崩溃恢复 | 46.7 s | Batch A |
| 带取消目录统计 `~/Develop/app` | 4.59 s | Batch A |

本轮对 SQLite 与真实索引重新实测，见 `19-real-performance-benchmarks.md`。
