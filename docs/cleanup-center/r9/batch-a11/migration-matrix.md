# Batch A.1.1 迁移矩阵

| 模块 | 修改前来源 | 修改后来源 | 独立基础扫描 | 必要额外读取 | 结果一致性 | 状态 |
|---|---|---|---|---:|---|---|
| 索引 / Inventory | 原生并行枚举 | 原生并行枚举（唯一基础枚举） | 1（范围根） | 缺位元数据补查、降级计数 | 基准事实源 | 保持 |
| Disk | `diskj::start_disk_scan` → `disk::scan_disk_scope` read_dir 递归 | `muxlayer_index::derive::derive_views` 从已发布 SQLite generation 构造 `DiskScanSnapshot`；`diskj::install_derived_disk_snapshot` | **0** | SQLite 读取（记录 IndexRead） | derive_test：文件/目录/硬链接/符号链接/分类与索引一致；`AccessSnapshot` 目录枚举 = 0 | 已迁移 |
| Large | 复用 disk 快照（无快照则独立扫描） | 由 derive 生成的共享 `ScanSnapshot` + `large::scan_large_from_snapshot`；协调器用 `start_large_scan_from_inventory`（无快照时拒绝而不是回扫磁盘） | **0** | 仅内容/保护判断所需元数据（当前实现不再读文件内容） | derive_test：阈值 4096 命中 `large.bin`，目录枚举 0 | 已迁移 |
| Dupes 候选 | 复用 disk 快照（无快照则独立扫描） | 同上，`dupes::scan_duplicates_from_snapshot`；协调器 `start_dupes_scan_from_inventory` | **0** | 内容抽样/完整 SHA-256 确认（必要内容验证，允许） | derive_test：重复组 1、对象副本 2、硬链接作为别名不重复计数，目录枚举 0 | 已迁移 |
| Developer discovery | `WalkDir` 全范围 discovery | 未迁移：仍走 `diskj` 旧 `manager.start_scan_with_resolved` → `scan.rs::discover_root` WalkDir | **1（仍存在）** | Manifest 读取、git/cargo 子进程、工具探针 | 与 Batch A.1 一致（49.31s / 555 子进程基线） | **未迁移** |
| Developer sizing | 每个项目 `walk_inventory_with_sink` 递归 sizing | 未迁移：仍按项目调用 inventory walk | **重复项目遍历** | 同上 | 与 Batch A.1 一致 | **未迁移** |
| Smart | `rules.rs` 规则定向 `read_dir`/`summarize_dir`/WalkDir | 未迁移：仍走 `start_smart_scan_scoped` 规则遍历 | **1（定向目录遍历）** | 规则安全元数据/摘要 | 与 Batch A.1 一致 | **未迁移** |

## 结论

- Disk / Large / Dupes 已从统一持久清单派生，派生阶段**不再枚举文件系统目录**（自动化证明）。
- Developer（discovery + sizing）与 Smart 仍独立遍历；因此“一次扫描五个模块共享”**未完全达成**：
  `SINGLE_PASS_SCANNING = FAIL`（存在独立基础扫描与项目重复 sizing），
  `SHARED_INVENTORY_MIGRATION = PARTIAL`，`BATCH_A1_1_IMPLEMENTATION = PARTIAL`。
- 本批次已完成的基础：统一 Inventory 读取入口（`derive_views`/SQLite generation 读取 + `data_scope_key`）、跨模块文件访问统计（`access.rs`）、协调器派生接入、generation/缓存失效、前端索引事件监听。
- 剩余迁移路径：Developer discovery 改为按标记名查询索引 + sizing 按目录聚合/递归查询索引；Smart 规则改为消费索引目录摘要与条目查询（保留全部安全检查与内容确认）。
