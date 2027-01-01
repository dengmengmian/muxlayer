# MuxLayer Cleanup Engine R9 — Batch A.1.1 Closure / A.1.2 / A.1.3 / A.1.4 / A.2 最终交付报告

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- 起始基线：`c136424`（tree `9136358`）
- 参考 main：`4fba70c`（未修改）
- 日期：2027-01-01
- 性质：**核心增量引擎、发布一致性、统计真实性与子进程治理完成；首批结果延迟、增量峰值内存、5M 索引空间、真实 Desktop GUI、Windows 真机与跨模块候选全局合并仍未完全达成。Overall = PARTIAL。**

---

## 1. 最终状态

```text
EVENT_SEMANTICS = PASS（EntryKind + RefreshIntent；文件事件只刷新父目录直接子项）
INCREMENTAL_SCOPE = PASS（真实 HOME 二次扫描目录枚举 377,708 → 21；子树刷新 0）
INCREMENTAL_ACCOUNTING = PASS（普通文件增量 delta；复杂共享对象回退全量；parity 26/26）
CHANGESET_AND_BUSINESS_INVALIDATION = PASS（有界 ChangeSet + 模块级 revision + 选择性复用）
PUBLICATION_CONSISTENCY = PASS（publication lock 内 verify+bump+install；失败保留旧快照）
CONFIG_PROTECTION_REVISIONS = PASS（非零填充；按 Large/Dupes/Smart/Developer 拆分；不触发全盘重扫）
ACCESS_METRICS_TRUTHFULNESS = PASS（contentReads/Hashes/bytes/manifest/verification/processNames 实测非零）
EXTERNAL_SUBPROCESSES = PASS（开发目录 571→110；HOME 643→136；内部磁盘 644→207（首次，接近目标）/135（二次））
FIVE_MODULE_INCREMENTAL_PARITY = PASS（真实文件变更逐模块验证 + 全新全量扫描对账）
INDEX_5M_CRASH_RECOVERY = PASS（崩溃退出码 99；旧 generation 完整；恢复 0.96ms）
FIRST_RESULT_LATENCY = FAIL（真实 HOME 49.89s；开发目录 12.19s；内部磁盘 77.00s；目标 ≤3s 未达）
INCREMENTAL_PEAK_MEMORY = PARTIAL（HOME 964MB→1,129MB；内部磁盘 944MB→1,424MB；增长未消除）
INDEX_SIZE_5M = FAIL（1.54GB ≈ 308MB/百万条；目标 ≤150MiB/百万条未达）
INDEX_5M_WRITE_TIME = PARTIAL（写入 59.7s，finish 15.96s；总耗时目标 ≤40s 未达）
CROSS_MODULE_CANDIDATE_MERGE = PARTIAL（同一 plan 去重 + 跨 scope 物理去重保留；全局跨模块候选合并未完成）
REAL_DESKTOP_GUI = NOT_EXECUTED（无隔离验收包/AX 权限；已执行前端 store/IPC/构建自动化验证）
WINDOWS_NATIVE_RUNTIME = BLOCKED（本机无 Windows 环境）
WINDOWS_INDEX_CROSS_CHECK = BLOCKED（缺 MSVC SDK）
DATA_SAFETY = PASS（真实 HOME/磁盘只读；清理/恢复/故障注入回归全部通过）
BATCH_A12_OVERALL = PARTIAL
READY_FOR_BATCH_B_WITH_LIMITS = YES（限制见第 8 节）
PUSH = NOT_EXECUTED
TAG = NOT_EXECUTED
RELEASE = NOT_EXECUTED
```

---

## 2. 关键结论（直接回答）

1. **普通文件变化还会递归刷新整个目录吗？** 不会。`EventQueue` 用 `EntryKind` 与 `RefreshIntent` 分离对象类型与刷新范围；文件事件折叠为父目录 `RefreshDirectChildren`；目录 `Modified/Other` 事件只增加该目录直接子项与父目录直接子项两个有界刷新；只有显式 `RefreshSubtree` 才递归，连续性丢失走全量重校准。
2. **HOME 根目录文件变化会重新访问 377,696 个目录吗？** 不会。真实 HOME 二次扫描目录枚举从 377,708 降至 21（`evidence/benchmark-summary.json`）；受控 `scenario_21` 断言 `dirs_refreshed=1`、`subtree_refreshes=0`。
3. **父子目录事件合并会互相吞掉吗？** 不会。父目录 `Direct` 不覆盖子目录 `Subtree`；父目录 `Subtree` 覆盖后代；同路径意图取并集；`watcher` 单元测试与 `scenario_22` 验证。
4. **增量刷新还会每次读取全部业务索引记录吗？** 普通唯一文件变化不再全表重算 Accounting；使用受影响对象前后快照与条目类型增量更新 `AccountingSummary`。硬链接、APFS clone、未知分配、非普通对象或任何负数/不一致自动回退 `compute_accounting_for_scope`，并在报告中记录 `accountingMode`。
5. **无关文件变化还会重跑全部项目与 13 条智能规则吗？** 不会。`ChangeSet`（上限 4096 条，超出 `truncated=true`）驱动模块级失效：Large/Dupes/Smart/Developer 各自有配置 revision 与保护 revision；未受影响模块缓存 rebase 到新 generation 并跳过。真实集成测试覆盖新增大文件、同大小内容变化、安装包、项目源文件、删除文件、阈值修改、保留天数修改，并与全新全量扫描逐模块对账。
6. **发布竞态解决了吗？** 是。`CleanupShared.publication_lock` 下完成“generation + 配置 revision + 持久索引版本校验 → bump → 安装 Disk 快照/共享快照”；锁内不执行扫描、外部进程或大型查询；失败/取消保留旧快照；后台/显式 refresh 的 bump+clear 使用同一临界区。
7. **protection/configuration revision 还是 0 吗？** 不是。`InventoryVersion` 填充非零 revision；全局 derive 版本包含保护规则、额外保护路径、阈值、保留天数、范围/排除、算法版本、工具环境；模块版本拆分为 Large/Dupes/Smart/Developer，Smart 还包含已安装应用集合与运行中应用状态。
8. **访问统计真实吗？** 重复抽样、全量 SHA-256、字节数、清单读取、执行前安全复核与外部进程名称均已接入并实测非零：真实 HOME 首次 `contentReads=33`、`fullContentHashes=23`、`bytesHashed=144,892,484`、`manifestReads=1018`；Developer worker 线程显式设置 consumer。
9. **Git/Cargo 子进程降下来了吗？** 是。主工作树且无 linked worktree 的仓库静态解析 HEAD/ref，不再调用 `git rev-parse`/`git worktree list`；`git --version` 进程内缓存；`node_modules` Git 跟踪检查按仓库批量一次 `git ls-files`；Spotlight `mdls` 结果 1 小时内复用。真实开发目录 571→110、HOME 643→136 达到 <200 目标；内部磁盘首次 207（略高于 200，二次 135）。
10. **增量业务结果与全量一致吗？** 是（夹具级）。`cleanup_r9_a12_incremental_test` 对五种变更与三种配置修改验证模块失效/复用，并最终与全新 manager 完整扫描对账 Disk 文件/目录/分配字节、Large 路径集合、Dupes 分组/可回收字节、Dev 项目路径/资产类型、Smart 规则项计数全部一致。
11. **5M 崩溃恢复可信吗？** 是。新跑 5M synthetic：崩溃子进程 `process::exit(99)`，父进程断言退出码 `Some(99)` 后重开，`verify_healthy` 通过、旧 generation 文件数完整保留、恢复耗时 0.96ms。
12. **还有哪些没达标？** 首批结果延迟、增量峰值内存增长、5M 索引空间/写入目标、真实 Desktop GUI 验收、Windows 真机与 index 交叉编译、跨模块候选全局物理合并、大库深层损坏自动恢复钩子（R9-050）。

---

## 3. 真实基准对照（release，2027-01-01 最终实跑）

环境：macOS arm64 Darwin 25.6.0，8 逻辑核，16 GiB，内部 APFS；真实用户目录只读；索引/appdata 写入临时目录并清理。

| 场景 | 指标 | 上轮基线 | 本轮首次 | 本轮二次/无变化 | 目标 | 判定 |
|---|---|---:|---:|---:|---:|---|
| 多生态夹具 | 首次总耗时 | 3.67s | 3.83s | 0.01s | ≤15s(开发)/≤30s(HOME) | PARTIAL/FAIL |
| 多生态夹具 | 索引阶段 | 0.03s | 0.03s | 0.00s | ≤35s(HOME) | PASS |
| 多生态夹具 | 首批有效结果 | 2.65s | 2.74s | — | ≤3s | PASS |
| 多生态夹具 | 外部子进程 | 45 | 13 | 0 | <200 | PASS |
| 多生态夹具 | 二次扫描目录枚举 | — | 17 | 0 | 仅脏目录 | PASS |
| 多生态夹具 | 峰值 RSS | — | 61632 KiB | 56320 KiB | 增长受控 | PASS |
| 100k 文件 | 首次总耗时 | 4.26s | 4.46s | 0.01s | ≤15s(开发)/≤30s(HOME) | PARTIAL/FAIL |
| 100k 文件 | 索引阶段 | 0.68s | 0.71s | 0.00s | ≤35s(HOME) | PASS |
| 100k 文件 | 首批有效结果 | 3.52s | 3.56s | — | ≤3s | FAIL |
| 100k 文件 | 外部子进程 | 46 | 13 | 0 | <200 | PASS |
| 100k 文件 | 二次扫描目录枚举 | — | 101 | 0 | 仅脏目录 | PASS |
| 100k 文件 | 峰值 RSS | — | 77088 KiB | 77120 KiB | 增长受控 | PASS |
| 真实开发目录 | 首次总耗时 | 23.09s | 18.92s | 0.12s | ≤15s(开发)/≤30s(HOME) | PARTIAL/FAIL |
| 真实开发目录 | 索引阶段 | 9.29s | 8.79s | 0.00s | ≤35s(HOME) | PASS |
| 真实开发目录 | 首批有效结果 | 13.14s | 12.19s | — | ≤3s | FAIL |
| 真实开发目录 | 外部子进程 | 571 | 110 | 0 | <200 | PASS |
| 真实开发目录 | 二次扫描目录枚举 | — | 65974 | 0 | 仅脏目录 | PASS |
| 真实开发目录 | 峰值 RSS | — | 312208 KiB | 312288 KiB | 增长受控 | PASS |
| 真实 HOME | 首次总耗时 | 88.68s | 64.50s | 5.33s | ≤15s(开发)/≤30s(HOME) | PARTIAL/FAIL |
| 真实 HOME | 索引阶段 | 61.17s | 44.22s | 1.98s | ≤35s(HOME) | FAIL |
| 真实 HOME | 首批有效结果 | 69.10s | 49.89s | 4.67s | ≤3s | FAIL |
| 真实 HOME | 外部子进程 | 643 | 136 | 2 | <200 | PASS |
| 真实 HOME | 二次扫描目录枚举 | — | 378411 | 21 | 仅脏目录 | PASS |
| 真实 HOME | 峰值 RSS | — | 964448 KiB | 1129344 KiB | 增长受控 | PARTIAL |
| 真实内部磁盘 | 首次总耗时 | 106.06s | 100.02s | 39.98s | ≤15s(开发)/≤30s(HOME) | PARTIAL/FAIL |
| 真实内部磁盘 | 索引阶段 | 77.56s | 70.14s | 4.58s | ≤35s(HOME) | PASS |
| 真实内部磁盘 | 首批有效结果 | 84.87s | 77.00s | 10.20s | ≤3s | FAIL |
| 真实内部磁盘 | 外部子进程 | 644 | 207 | 135 | <200 | FAIL |
| 真实内部磁盘 | 二次扫描目录枚举 | — | 741531 | 113 | 仅脏目录 | PASS |
| 真实内部磁盘 | 峰值 RSS | — | 944400 KiB | 1423824 KiB | 增长受控 | PARTIAL |

原始脱敏数据见 `evidence/benchmark-summary.json`；5M 索引/崩溃数据见 `evidence/index-5m-crash.json`。

### 3.1 关键变化解释

- **真实开发目录**：总耗时 23.09s → 18.92s；子进程 571 → 110（git 34 / cargo 64 / 其他 12）；dev 模块 6.64s；无变化重扫 117ms → 121ms（夹具 6–7ms）。
- **真实 HOME**：首次 88.68s → 64.50s；索引阶段 61.17s → 44.22s；子进程 643 → 136；二次扫描 145.32s → 5.33s；目录枚举 377,708 → 21；索引阶段 126.81s → 1.98s；二次扫描 Developer 被证明不受影响而跳过，外部子进程 2。
- **真实内部磁盘**：首次 106.06s → 100.02s；子进程 644 → 207；二次扫描 41.57s → 39.98s；目录枚举 81,399 → 113；索引阶段 77.56s → 4.58s。
- **二次扫描**：真实 HOME 的无关变化跳过 Developer（5.33s）；内部磁盘基准运行期间仍有项目/系统路径变化，Developer 按规则重新执行（39.98s）；无关变化跳过由受控 `cleanup_r9_a12_incremental_test` 与 `unrelated_file_change_skips_unaffected_modules` 证明。
- **首批结果**：仍必须等待索引提交后派生 Disk，真实 HOME 49.89s、内部磁盘 77.00s、开发目录 12.19s，均未达 ≤3s。

---

## 4. 各阶段结果

### 4.1 Batch A.1.1 Closure

| 项 | 结果 | 证据 |
|---|---|---|
| R9-094 发布临界区 | FIXED | `publication_lock` + verify/bump/install 单临界区；失败保留旧快照；`protection_and_configuration_revisions_invalidate_cached_inventory` |
| R9-095 配置/保护 revision | FIXED | 全局与模块级 revision 非零；配置修改只失效对应模块；`configuration_change_invalidates_only_affected_modules` |
| R9-093 访问指标 | FIXED | 内容/哈希/字节/清单/安全复核/进程名；`content_reads_samples_and_hashes_are_counted_per_consumer`；真实基准非零 |
| 上轮修复回归 | PASS | cleanup 231 / index 62 / Tauri cleanup 30 全绿 |

### 4.2 Batch A.1.2 真实增量

| 项 | 结果 | 证据 |
|---|---|---|
| 事件语义与队列合并（R9-086～089） | PASS | `watcher.rs` 新模型 + 4 单元测试；`incremental_test` 26 场景 |
| 增量 Accounting（R9-090） | PASS | `try_incremental_accounting` + 全量回退；`accountingMode` 断言；parity |
| ChangeSet 与五模块业务失效（R9-091） | PASS | `ChangeSet`/`pending_changes`/模块 revision；`cleanup_r9_a12_incremental_test` 8 场景 + 全量对账 |
| Git/Cargo 子进程（R9-092） | PASS（开发/HOME <200；内部磁盘首次 207 接近目标） | 静态主工作树、批量 `git ls-files`、`mdls` TTL、`git --version` 缓存；真实基准 110/136/207 |
| 增量峰值内存（R9-096） | PARTIAL | HOME 964MB→1,129MB；内部磁盘 944MB→1,424MB；旧/新快照仍并存 |

### 4.3 Batch A.1.3 首次性能、存储与恢复

| 项 | 结果 | 证据 |
|---|---|---|
| 5M 写入/恢复 | PARTIAL/PASS | 写入 59.7s、finish 15.96s、DB 1.54GB、崩溃恢复 0.96ms；空间与写入目标未达 |
| 崩溃子进程退出原因 | PASS | 退出码 99 强断言；重开健康检查 + 旧 generation 保留 |
| 首次 HOME/磁盘时延 | PARTIAL | HOME 64.5s、磁盘 100.0s；索引阶段 44.2s/70.1s |
| 开发扫描性能 | PASS（模块）/ PARTIAL（总耗时） | 开发目录 18.9s，dev 6.64s，子进程 110 |

### 4.4 Batch A.1.4 Desktop

| 项 | 结果 | 证据 |
|---|---|---|
| Tauri IPC / 统一协调器 | PASS（自动化） | Tauri lib 2248 + cleanup 集成 30 全绿 |
| React Store 流式刷新/取消/partial | PASS（自动化） | vitest 82 文件 1144 通过；新增 skipped 模块视图刷新测试 |
| 类型与生产构建 | PASS | `tsc --noEmit`、`vite build` |
| 真实 GUI 全流程与截图 | NOT_EXECUTED | 未构建隔离验收包/未取得 AX 自动化权限；不冒充 PASS |

### 4.5 Batch A.2 覆盖率、计量与对账

| 项 | 结果 | 证据 |
|---|---|---|
| 覆盖记录与 partial 传播 | PASS | coverage JSON 持久化；真实 HOME/磁盘 partial 权限拒绝如实呈现 |
| 统一计量口径（硬链接/克隆/unknown/cleanable=false） | PASS（既有实现 + 回归） | `r9_accounting_test` 4 项 + cleanup 231 全绿 |
| 实际释放观察值 | PASS（既有实现 + 回归） | `observed_volume_delta_bytes` 与隔离恢复/故障注入测试 |
| 反向 Top100 / 未分类空间清单 | 未新增 | 真实磁盘覆盖计数与 unknown/shared 已有；未产出新的反向清单 |
| 跨模块候选全局物理合并（R9-013） | PARTIAL | 同一 plan 路径去重 + 跨 scope 硬链接/克隆物理去重保留；全局候选合并未实现 |

---

## 5. 验证

| 验证 | 结果 |
|---|---|
| `cargo test -p muxlayer-cleanup`（固定 `RUSTC_WRAPPER=`、`CARGO_INCREMENTAL=0`） | **231 passed / 0 failed**（32 test binaries） |
| `cargo test -p muxlayer-index --tests` | **62 passed / 0 failed**（7 test binaries） |
| Tauri lib tests | **2248 passed / 0 failed** |
| Tauri cleanup integration（unified / a11 final / a12 incremental / r7 / fault injection） | **30 passed / 0 failed** |
| `npx tsc --noEmit` | PASS |
| `npx vitest run` | **82 files / 1144 passed** |
| `npx vite build` | PASS |
| 5M synthetic + crash child | PASS（exit 99；恢复 0.96ms） |
| 五个 release ignored 基准 | 全部实际执行（见第 3 节） |
| `git diff --check` | PASS |
| Windows cleanup 交叉 / Windows index 交叉 / Windows 真机 | 本轮未重跑 / BLOCKED / BLOCKED |

---

## 6. 安全与数据保护

- 真实 HOME、`~/Develop`、内部磁盘全部只读；所有写入仅在临时目录，测试后清理。
- 保留并回归：Cargo split build-dir、三类锁文件、多锁扫描/计划/执行验证、Git tracked `node_modules`、Monorepo/linked worktree 保护、中文/空格/特殊路径、重复文件硬链接代表、目录树身份校验、受保护文件不可进入推荐清理、`cleanable=false` 归零、同卷隔离、不覆盖恢复、Unix fd-relative + `O_NOFOLLOW`、执行前身份/目录变化复核。
- 新增安全约束：发布锁内不执行 I/O 密集操作；增量 accounting 对任何共享/未知对象保守回退全量；`ChangeSet` 截断时业务模块全量重算；外部 Git/Cargo 探针仍使用参数数组、无 shell、超时、取消杀进程组、输出上限。

---

## 7. 资源与 Git

- 临时目录清理：`/private/tmp/muxlayer-r9-a12-bench`、`/private/tmp/r9-a12-evidence` 在工作区证据落盘后删除；未修改真实用户文件。
- 分支：`cleanup-engine-r9`；未创建分支/worktree；未修改 main；未 push/tag/release。
- Git 账本见 `evidence/cleanup-ledger.json`。

---

## 8. 剩余限制（不得当作已完成）

1. **首批有效结果延迟**：真实 HOME 49.89s / 内部磁盘 77.00s，未达 ≤3s；需在索引提交前流式发布可展示结果。
2. **增量峰值内存**：旧 Disk/Dev 快照与新结果并存，二次扫描峰值仍增长（HOME +165MB、内部磁盘 +480MB）；需按模块发布/释放旧结果或持久化中间状态。
3. **5M 索引空间与写入**：1.54GB（≈308MB/百万条）超过 ≤150MiB/百万条；写入 59.7s 超过 ≤40s 目标。
4. **真实 Desktop GUI 验收**：未运行隔离验收 App 的 AX/截图全流程；仅自动化 IPC/store/构建通过。
5. **Windows**：无真机；`muxlayer-index` Windows 交叉编译缺 MSVC SDK；不得宣称 Windows 原生验证通过。
6. **跨模块候选全局物理合并**：Developer/Smart/Large/Dupes 仍可能对同一物理对象各自给出候选；计划级同路径去重和索引层跨 scope 物理去重已保留。
7. **深层索引损坏自动恢复**：`open_or_recover` 仅结构检查/整库损坏移开；大库深层页损坏仍由查询暴露（R9-050）。
8. **反向空间对账/未分类 Top100**：本轮未新增完整反向清单；覆盖率与 partial 原因已如实记录。
