# 增量与业务一致性验收矩阵

## 1. 索引层（`muxlayer-index/tests/incremental_test.rs`，26 场景全部通过）

| ID | 场景 | 覆盖 |
|---|---|---|
| I01 | 新增普通文件 | `scenario_02_add_single_file`，ChangeSet added，`incremental_delta` |
| I02 | 删除普通文件 | `scenario_03_delete_single_file`，ChangeSet removed |
| I03 | 修改已有文件大小 | `scenario_04_modify_file_size`，old/new size 记录 |
| I04 | 内容变化大小不变 | `scenario_05_content_change_same_size` |
| I05 | 文件改名/目录移动/大目录重命名 | `scenario_07`、`scenario_08` |
| I06 | 跨边界移动、删除后同名重建 | `scenario_09`、`scenario_10` |
| I07 | 硬链接增删 | `scenario_11`（回退全量 accounting） |
| I08 | 批量变化、扫描中变化 | `scenario_12`、`scenario_14` |
| I09 | 中断回滚、事件丢失全量重校准 | `scenario_13`、`scenario_15` |
| I10 | 权限变化、卷身份变化 | `scenario_16`、`scenario_17` |
| I11 | 隔离恢复、外部恢复 | `scenario_18`、`scenario_19` |
| I12 | 游标不可证明 → 全量重扫 | `scenario_20` |
| I13 | 根目录文件变化只刷新根目录（R9-086/087） | `scenario_21`：`dirs_refreshed=1`、`subtree_refreshes=0` |
| I14 | 父直接刷新不吞掉子子树意图（R9-089） | `scenario_22` |
| I15 | 事件队列语义与合并规则 | `watcher::tests` 4 项新增（文件折叠、父子意图、子树覆盖、ReconcileScope） |

所有增量场景均与独立完整扫描逐项比对：条目路径/身份/大小/时间、files/dirs/symlinks、logical/allocated/shared/unknown/reclaimable、hardlink dedup、目录聚合 Top200。

## 2. 五模块业务层（`src-tauri/tests/cleanup_r9_a12_incremental_test.rs`）

| 场景 | 变更 | 期望重算模块 | 期望复用模块 | 结果 |
|---|---|---|---|---|
| A | `data/newlarge.bin` 1.5MiB | Disk、Large、Dupes | Dev、Smart | PASS |
| B | `dup-b.bin` 同大小改内容 | Disk、Large、Dupes | Dev、Smart | PASS |
| C | `Downloads/new.dmg` 4KiB | Disk、Smart | Large、Dupes、Dev | PASS |
| D | 项目源文件 `work/app/src/index.js` | Disk、Dev | Large、Dupes、Smart | PASS |
| E | 删除 2MiB 重复文件 | Disk、Large、Dupes | Dev、Smart | PASS |
| F | Large 阈值 1→2MiB | Disk、Large | Dupes、Dev、Smart | PASS |
| G | Dupes 阈值 1→2MiB | Disk、Dupes | Large、Dev、Smart | PASS |
| H | keep_days 7→14 | Disk、Dev、Smart | Large、Dupes | PASS |
| 最终对账 | 与全新 manager 完整扫描对比 | — | — | Disk 文件/目录/分配字节、Large 路径集合、Dupes 分组与可回收字节、Dev 项目路径与资产类型计数、Smart 规则项计数全部一致 |

## 3. 关键边界

- `ChangeSet` 上限 4096 条，超出或子树删除/替换时 `truncated=true`，业务模块自动全量重算，不猜测。
- 增量 accounting 仅在所有受影响对象为普通唯一文件或非文件对象、上一摘要 `unknownBytes=0` 且无硬链接/克隆共享时走 delta；否则回退 `compute_accounting_for_scope`。
- 选择性复用要求 scope、阈值、保护 revision、模块配置 revision 全部匹配；任何一项不匹配都重新执行对应模块。
- 保护规则变化会改变 `protection_revision`，所有业务模块重新执行；配置变化只失效对应模块。
