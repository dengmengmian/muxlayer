# Batch A.1.1 独立复审记录

方式：独立子代理对基线 `b45bf42` 之上的工作区改动做只读代码复审（`derive.rs`、`access.rs`、`unified.rs`、相关 adapter 与测试）。复审确认 6 项 P1，无 P0。

## 发现与处理

| # | 级别 | 问题 | 处理 | 复验 |
|---|---|---|---|---|
| 1 | P1 | `derive.rs` 目录归属/父子查找使用 `dir_global.iter().find(...)` 线性扫描 → 百万目录 O(N²) | **已修复**：重写 derive，使用 `gi_by_id: HashMap` 与按序 `local` 向量，目录/节点/snap 索引全部 O(1) 查表 | `derive_test` 3 passed |
| 2 | P1 | 嵌套 package（.app/.framework 内再出现 package 名）与系统元数据目录会产生 `parent=None` 孤儿节点或统计缺失 | **已修复**：目录按父先序单遍计算 `hidden_system`、`pkg_owner`；package 子树内任何目录都归外层 package，且不再物化节点；系统元数据子树整棵隐藏 | 新增 `package_and_system_metadata_subtrees_follow_disk_and_snapshot_semantics` PASS |
| 3 | P1 | 派生共享快照为 package / 系统元数据子树也生成 SnapDir/SnapFile（旧 walker 不记录 package，.Skip 目录不记录），大机器 .app 可能耗尽 4M 记录上限导致 large/dupes 失败 | **已修复**：快照仅对 `!hidden_system && !inside_package && !is_package` 的目录建 SnapDir，文件仅在该目录 snap_idx 存在时记录；与直接 walker 语义一致 | 新测试断言 My.app/.Spotlight 不进入快照，plain.txt 进入 |
| 4 | P1 | derive 失败或 `snapshot_truncated` 时未清理 `scan_snapshot` / 未 bump generation，旧 disk/large/dupes 缓存可能被下一轮无变化路径复用 | **已修复**：进入派生阶段前 `shared.bump_generation()` + `shared.clear_scan_snapshot()`；失败/截断不再有旧快照可复用，旧缓存 generation 失效；large/dupes 派生入口失败即返回错误而非回退扫描 | 代码复核；Tauri 既有测试通过 |
| 5 | P1 | derive 三处 SQL 使用 `NOT INDEXED` 并重复读取目录表（一次全量 + 一次 ctime/flags），多 scope 放大 | **已修复**：重写为单次目录查询（含 ctime/flags）、去掉 `NOT INDEXED`、条目查询单次流式；`.git` 探测单次查询 | `derive_test` 通过；`index_rows_read` 仍记录 |
| 6 | P1 | `duplicate_min_size_mb=0` 时快照下限 256KB 导致 derived-only 稳定失败 | **核实不成立**：`floor = min(large_bytes, dupes_bytes, 256KiB)`，dupes=0 时 floor=0，`min_recorded_size_bytes=0 <= min_size(0)`，`reusable_snapshot` 通过；派生测试使用 min_bytes=0 全量记录 5 文件通过。保留此语义并在 `duplicate_min_size_mb=0` 时记录所有普通文件（含 0 字节，dupes 自身跳过 0 字节） | 既有 derive_test(min=0) PASS |

## 复验

- `muxlayer-index`：**49 passed**（4 unit + 24 incremental + 18 index integration + 3 derive）。
- `muxlayer-cleanup`：229 passed。
- Tauri `cleanup_r9_unified_test`：5 passed。
- 前端 `tsc --noEmit` + 相关测试通过（复审修复未改前端）。
- 未新增安全边界变化；未修改 cleanup 执行/隔离/保护路径。
