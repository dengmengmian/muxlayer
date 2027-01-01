# Incremental, Performance and Memory — Batch A Final Closure

## 1. 结论摘要

- **R9-101 根因已定位并修复**：上轮整盘二次扫描 39.98s 的直接原因是
  `delete_subtree` 无条件把 `ChangeSet.truncated` 设为 true，且
  `pending_changes` 合并时丢失了子树失效事实；因此所有模块被判定为
  `changeset_truncated` 全量重算。现在子树删除携带文件数/最大文件大小/未知
  大小事实，并按模块作用域判断；`ChangeSet::merge_bounded` 统一负责合并。
- **严格无变化重检**：受控夹具 5ms（0 子进程，五模块全部 skipped）；
  100k 文件夹具 5ms（0 子进程）。
- **受控小变化**：单普通文件 186ms（1 子进程，仅 Disk+Smart）；单项目源码
  637ms（11 子进程，仅 Disk+Dev+Smart）；单大文件 197ms（1 子进程，
  Disk+Large+Dupes+Smart）。
- **真实 HOME**：首次 58.49s（索引 39.81s，首批结果 45.16s，136 子进程），
  自然变化二次扫描 16.42s（自然变化使 Dev/Dupes/Large/Smart 重跑；Dev 跳过
  条件在受控用例和部分真实运行中验证，如早前一次 5.04s/2 子进程）。
- **真实内部磁盘**：首次 95.67s（索引 68.04s，首批结果 75.82s，137 子进程），
  自然变化二次扫描 30.43s（上一轮 39.98s；仍非严格无变化，index 4.17s、
  Disk derive 4.0s、Dev 22.1s、Dupes 4.9s、Large 0.13s、Smart 0.22s）。
- **未达目标（必须明确）**：真实首批业务结果仍为 75.8s/45.2s，远高于 ≤3s；
  开发目录外部子进程最终 run 216（曾测得 110，环境/项目状态不同，不拼接最优值）；
  整盘首次 95.7s 高于 ≤60s；HOME 索引 39.8s 高于 ≤35s；真实自然变化二次扫描
  仍会重跑全部模块（尚未做到项目级/规则级/文件级局部重算）；
  内存峰值与旧/新快照并存问题未消除。

## 2. 代码改动

| 位置 | 改动 |
|---|---|
| `crates/muxlayer-index/src/incremental.rs` | `ChangeSet` 增加 `invalidated_subtree_files` / `invalidated_subtree_max_file_bytes` / `invalidated_subtree_unknown_size`；`delete_subtree` 不再无条件 truncated，超过 4096 子树才截断；文件差异比较完整对象快照，避免未变文件产生 ChangeSet 噪声；新增 `ChangeSet::merge_bounded` 统一有界合并并保留失效事实。 |
| `src-tauri/src/cleanup/shared.rs` | `merge_pending_changes` 改用 `merge_bounded`，不再丢弃子树事实。 |
| `src-tauri/src/cleanup/unified.rs` | Large/Dupes 按阈值与子树事实/路径作用域判断；Smart 仅当变化落在 Smart 根（Library/Downloads/.Trash/tmp）才失效；Dev 变化判断与选择性复用原因 `module_reuse_reasons` 输出到 `ScanMetrics`；`changeset_*` 摘要指标输出。 |
| `src-tauri/src/cleanup/manager.rs` | `dev_changes_affect` 修复祖先目录元数据更新误伤所有项目（只在路径位于项目/worktree/global root 内部或相等时失效；子树失效仍按重叠判断）；新增回归测试 `ancestor_directory_update_does_not_invalidate_developer_scope`。 |
| `src-tauri/src/cleanup/apps_api.rs` | Spotlight `mdls` TTL 缓存绑定应用 path/bundle/version/build/目录与 Info.plist 元数据证据；升级/替换/移动失效，新增单测。 |
| `src-tauri/tests/cleanup_r9_a12_incremental_test.rs` | 新增子树失效作用域用例、祖先目录回归，并扩展全字段对账（Large/Dupes/Dev/Smart 完整候选与保护/摘要字段）。 |
| `crates/muxlayer-index/tests/incremental_test.rs` | 新增 ChangeSet 4095/4096/4097/10000 边界与 100k merge 边界测试。 |

## 3. 发布的基准（统一候选 release，见 evidence）

环境：macOS arm64，Darwin 25.6.0，8 逻辑核，16 GiB，APFS；真实目录只读；
SQLite/appdata 位于临时目录。原始输出保留 `run_id`、commit/tree、binary hash、
RSS before/peak/after、按阶段耗时、ChangeSet、每模块复用原因与子进程计数。

| 场景 | 首次/结果 | 二次或增量 | 子进程 | 峰值 RSS |
|---|---:|---:|---:|---:|
| 受控夹具（offline） | 首次 3.41s，首批 2.62s | 无变化 5ms；单普通文件 186ms；单项目文件 637ms；单大文件 197ms | 13 / 0 / 1 / 11 / 1 | 62.7MB / 57.4MB |
| 多生态夹具 | 首次 3.55s，首批 2.67s | 变化扫描 126ms（仅 Smart 受影响；夹具位于临时根） | 13 / 1 | 62.5MB / 56.9MB |
| 100k 文件 | 首次 4.14s，首批 3.59s，索引 0.64s | 无变化 5ms | 13 / 0 | 77.8MB / 77.8MB |
| 真实开发目录 | 首次 21.35s，首批 12.29s，索引 8.89s | 无变化 30ms | 216 / 0（子进程超目标） | 326.2MB / 330.4MB |
| 真实 HOME（最终清场 run） | 首次 58.49s，首批 45.16s，索引 39.81s | 自然变化二次 16.42s（全部模块重跑）；另一次无编辑 run 5.04s（Dev/Large 跳过，2 子进程） | 136 / 134（5.04s run 为 2） | 925MB / 1.14GB |
| 真实内部磁盘（最终清场 run） | 首次 95.67s，首批 75.82s，索引 68.04s | 自然变化二次 30.43s（全部模块重跑） | 137 / 135 | 1.16GB / 1.32GB |

注：真实基准期间不可避免地存在系统/临时目录自然变化；所谓“无变化”是相对
ChangeSet 为空而言。严格无变化的 6ms/5ms 来自受控夹具。不同日志独立记录
`run_id`，禁止跨 run 拼接最优数字。

## 4. 真实内部磁盘 39.98s 根因与阶段解释

- 39.98s 运行中 `ChangeSet.truncated=true`，所有模块 reason 为
  `changeset_truncated`：索引 4.58s、Dev ~21.5s、Disk ~4.6s、Dupes ~5.0s，
  合计吻合；目录只刷新 113 个，证明枚举不是瓶颈，**业务全量重算才是**。
- 修复后同一真实环境：自然变化二次 30.43s（索引 4.17s，Disk derive 3.98s，
  Dev 22.1s，Dupes 4.9s，Smart 0.22s，Large 0.13s）。降低约 9.5s，但真实
  运行仍有跨模块自然变化导致模块级重算，尚未达到对象级增量。
- 严格无变化场景五模块全部跳过（受控 6ms；100k 5ms；真实 HOME 的快速 run
  5.04s 中 Dev/Large 跳过）。子进程目标：开发目录最终 run 216（>150，受项目/工具环境探测影响）、HOME 136
  (<200)、整盘首次 137 (<200，比上轮 207 降低)，真实二次扫描仍 134/135
  （因 Dev 模块重跑；非“少量变化”的严格值）。

## 5. 仍然明确的缺口

1. **对象级增量未实现**：Developer 仍按模块全项目分析，Smart 仍按模块全规则
   计算，Disk 每次从索引完整派生目录树，Large/Dupes 仍按模块读共享快照。
2. **首批结果仍未流式化**：`first_result_ms` 仍包含索引提交+derive；实现真实
   索引提交前临时业务结果（Provisional/Verified 状态与前端展示）仍是 P1。
3. **内存**：新增阶段 RSS 指标；旧/新 Disk/Shared 快照并存与 derive 峰值仍高
   （HOME 二次 +213MB，整盘二次 +548MB）。未做共享子树/流式释放改造。
4. **长稳**：完成了 30 次无变化重扫、20 次取消/重启循环（最大取消调用 0ms、
   最大停止 15ms，无持续 RSS 增长）；30 分钟真实监听长稳与 100 次受控文件
   增量未在本轮执行，不能宣称通过。
