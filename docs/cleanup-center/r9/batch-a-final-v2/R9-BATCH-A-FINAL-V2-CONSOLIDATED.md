# MuxLayer Cleanup Engine R9 — Batch A Final Closure v2 最终报告

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（本地提交；未合入 main、未 push、未 tag、未 release、未替换已安装应用）
- 初始 HEAD：`6a27ffe`；本地 main：`4aa588c346ed8cbe2ac8f3db65699a14902ae945`（未被本任务修改）
- 生产/测试代码候选：`fe54aada0684763e7ef654ebb6719f38eb984ac3`（tree `624085cd853c04c0338fe68f1c1e44a402e4c0b8`）
  - 生产实现提交：`2852d7e1adaf0a05033f5ab630cedec63762f5d3`
  - 审计脚本后续提交：`ae90840`、`1d53420`、`1f25742`（只改 `scripts/cleanup-engine-audit/a3_coverage_report.py`，不改运行时/测试源码）
- 日期：2027-01-02；Run ID：`r9a3-v2-final-20270102`
- 隔离根目录：`/private/tmp/muxlayer-r9-a3-r9a3-20270102-133547/`（真实用户目录只读）
- 总体判定：**PARTIAL**。A3.1 流式预览、A3.2 项目/规则级增量、A3.3 紧凑 v5 索引与 1M/5M 硬指标、A3.4 持久重复指纹、A3.5 后端全局候选适配与只读覆盖/反向对账均可复验；但对象级目录/大文件/Workspace 增量、全局选择到计划执行、P21–P30、真实 Desktop 交互 D01–D40、Windows index/Tauri 编译与原生运行、以及真实整盘性能/内存目标仍未闭合，不得宣称全部通过。

## 1. 最终状态矩阵

```text
R9_BATCH_A_FINAL_V2

SOURCE_RESEARCH_COMPLETE = PASS
ARCHITECTURE_IMPLEMENTATION = PARTIAL

SHARED_INVENTORY = PASS
SINGLE_PASS_SCANNING = PASS
STREAMING_SCAN = PASS
FIRST_VALID_RESULT = PARTIAL
TASK_SCHEDULING = PARTIAL

OBJECT_LEVEL_INCREMENTAL = PARTIAL
PROJECT_LEVEL_INCREMENTAL = PASS
RULE_LEVEL_INCREMENTAL = PASS
DIRECTORY_LEVEL_INCREMENTAL = PARTIAL
LARGE_FILE_INCREMENTAL = PARTIAL
DUPLICATE_GROUP_INCREMENTAL = PASS
INCREMENTAL_ACCOUNTING = PASS
INCREMENTAL_PARITY = PASS

FIRST_SCAN_PERFORMANCE = FAIL
REAL_INCREMENTAL_PERFORMANCE = PARTIAL
SUBPROCESS_PERFORMANCE = PARTIAL
MEMORY_PERFORMANCE = FAIL

INDEX_STORAGE_SIZE = PASS
INDEX_BUILD_PERFORMANCE = PASS
INDEX_CRASH_RECOVERY = PASS
INDEX_CORRUPTION_RECOVERY = PASS

GLOBAL_CANDIDATE_INTEGRATION = PARTIAL
GLOBAL_SELECTION = PARTIAL
CROSS_MODULE_DEDUPLICATION = PARTIAL
ACCOUNTING_CORRECTNESS = PARTIAL
PHYSICAL_RELEASE_VALIDATION = PARTIAL

FULL_DISK_COVERAGE = PARTIAL
REVERSE_COVERAGE_RECONCILIATION = PARTIAL
UNCLASSIFIED_SPACE_ANALYSIS = PASS

REAL_DESKTOP_BUILD = PASS
REAL_DESKTOP_RUNTIME = PARTIAL
REAL_DESKTOP_INTERACTION = BLOCKED
DESKTOP_D01_D40 = BLOCKED
DESKTOP_FIRST_RENDER = BLOCKED

MACOS_NATIVE_RUNTIME = PASS
WINDOWS_CLEANUP_COMPILE = PASS
WINDOWS_INDEX_COMPILE = BLOCKED
WINDOWS_TAURI_COMPILE = BLOCKED
WINDOWS_NATIVE_RUNTIME = BLOCKED

LONG_RUNNING_STABILITY = PASS
AUTOMATED_VALIDATION = PASS
INDEPENDENT_REVIEW = PASS
FINAL_CANDIDATE_CONSISTENCY = PASS
EVIDENCE_INTEGRITY = PASS
DATA_SAFETY = PASS
TEMPORARY_RESOURCE_CLEANUP = PASS

OPEN_P0 = 0
OPEN_P1 = 8
OPEN_P2 = 5
OPEN_P3 = 2

BATCH_A_IMPLEMENTATION_COMPLETE = PARTIAL
BATCH_A_VALIDATION_COMPLETE = PARTIAL
BATCH_A_FINAL_OVERALL = PARTIAL
READY_FOR_BATCH_B = PARTIAL

LOCAL_BRANCH_COMMITTED = YES
LOCAL_MAIN_INTEGRATION = NOT_REQUESTED
PUSH = NOT_EXECUTED
TAG = NOT_EXECUTED
RELEASE = NOT_EXECUTED
```

补充跨平台状态：

```text
MACOS_IMPLEMENTATION_STATUS = PARTIAL
MACOS_VALIDATION_STATUS = PARTIAL
CROSS_PLATFORM_IMPLEMENTATION_STATUS = PARTIAL
WINDOWS_COMPILE_STATUS = PARTIAL
WINDOWS_RUNTIME_STATUS = BLOCKED
BATCH_A_LOCAL_CLOSURE = PARTIAL
BATCH_A_CROSS_PLATFORM_CLOSURE = PARTIAL
```

> 状态约束：`FIRST_VALID_RESULT=PARTIAL` 因为后端真实枚举流已给出 ≤3s 的首条 provisional 计时（受控 2.64–2.72s，真实扫描 2.70–2.87s），但真实 Desktop 首帧渲染因锁屏无法验证。`INDEX_CORRUPTION_RECOVERY=PASS` 来自完整测试套件中的损坏隔离/恢复测试；`LONG_RUNNING_STABILITY=PASS` 仅在 30 分钟 soak 断言通过时成立（见第 14 节）。

## 2. 六个专项实际完成情况

| 专项 | 已完成 | 验证/证据 | 未完成/缺口 |
|---|---|---|---|
| A3.0 开源研究与基线 | 10 个仓库固定 commit 源码研究、许可证矩阵、架构决策、真实基线复跑 | `research/00–13`、`evidence/candidate.json`、`environment.json` | 第三方项目只做源码级对照，未构建运行；无冷缓存（warm/uncontrolled） |
| A3.1 实时流式与分阶段 | `ProvisionalPreview` 有界累积器、FullScanWriter observer、150ms 节流、`UnifiedStatus.provisional`、前端 `ProvisionalPreviewPanel`/store/i18n；预览 `state="provisional"` 不进入计划/清理 | `preview_stream_test`、`cleanup_r9_a3_streaming_test`、前端 1145 tests、真实扫描 `first_result_ms` | 任务优先队列未新增独立调度器；真实 Desktop 首帧因锁屏 BLOCKED |
| A3.2 对象级增量 | 显式 ChangeSet + 项目依赖闭包（12→1 reanalyzed，11 reused）+ Smart 规则级缓存/路径依赖映射 + 规划增量校验 | `cleanup_r9_a3_incremental_test`、`smart_rule_cache_test`、`incremental_test` 29 场景、`cleanup_r9_a12` | Directory Disk 树未做节点补丁；Large 未做文件对象级增量；Workspace/repository/asset 增量仅部分语义；Smart 跨日阈值变化有限制 |
| A3.3 紧凑索引与恢复 | Schema v5（scope_id、WITHOUT ROWID、meta 生成列、稀疏 clone/link 侧表、代表条目指针、精简/延迟索引）、批量多行写入、目录聚合/按需查询、hinted 会计 + SQL 对账、分块 staging 发布 | 100k/1M/5M 全部达标（见第 3 节）；1M/5M 5 阶段崩溃矩阵；损坏恢复测试；内存峰值 43/148/396MiB | 真实 HOME/内部盘索引仍超目标；目录节点局部派生未实现；真实大盘内存超目标；没有逐对象 heap profile |
| A3.4 重复持久指纹 | `ContentFingerprint` + `DupFingerprintCache`，按 dev/ino_hi/ino/size/mtime_ns/ctime_ms/algo 校验，局部组重算，DB 表 `index_content_fingerprints`（v4 保留） | `dupes_fingerprint_cache_test` 5 场景、DB roundtrip、真实 scan dupes 状态 | 执行前仍全量内容复核；未按磁盘 group id 做跨 scope 指纹共享 |
| A3.5 全局候选与覆盖 | 生产适配器 Smart/Large/Dupes/Developer → `CleanupCandidate`/`GlobalCandidateSet`，路径合并/对象去重/keep/保护/父目录阻断，`cleanup_global_candidates_view`/`cleanup_global_selection_set`；只读覆盖与独立参考对账脚本 | `global_candidates.rs` 4 单测、`candidates.rs` 核心语义测试、三套真实 coverage 报告 | UI 动态全局选择与统一计划执行未接线；P17/P21–P30 未真实执行；全局 eligible/recommended/selected 真实数值 unknown；coverage 未分类为路径启发式 |
| A3.6 Desktop/Windows/压力 | 隔离 debug bundle 构建（295.54MiB，测试 identifier）、隔离 HOME 启动进程存活 3s；Windows cleanup 交叉检查 PASS；30 分钟 soak 通过（见第 14 节） | `desktop-environment.json`、`windows-results.json`、`soak.json` | 锁屏屏蔽窗口，D01–D40 0/40 BLOCKED；无测试专用真实 WebView 自动化；Windows index/Tauri/原生 BLOCKED |

## 3. 真实性能对照

### 3.1 合成索引（Release，同一候选，macOS M3/16GiB/APFS）

| 规模 | 构建总耗时 | 写入 / 收尾 | 主库大小 | MiB/百万 | 峰值 RSS | Top100 | 普通分页 | 摘要 | 身份查询 | 目标/结论 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| 100k | 444.8ms | 323.9 / 120.9ms | 14,909,440B | 142.12 | 43.0MiB | 2.9ms | 3.4ms | 0.010ms | 0.028ms | ≤1s / ≤100MiB / ≤200ms PASS |
| 1M | 4,047.9ms | 3,317.4 / 730.5ms | 151,400,448B | 144.31 | 147.7MiB | 2.9ms | 5.9ms | 0.010ms | 0.029ms | ≤8s / ≤200MiB / ≤200ms PASS |
| 5M | 32,289.0ms | 27,788.2 / 4,500.8ms | 763,224,064B | 145.50 | 396.5MiB | 2.9ms | 3.9ms | 0.010ms | 0.027ms | ≤40s / ≤150MiB/M / ≤500MiB PASS |

- 5M WAL 峰值 30,352,072B（约 28.9MiB）；所有结果只来自 `evidence/storage-benchmarks.json`，未移动数据到外置文件规避计量。
- 收尾阶段耗时：写入后 `compute_aggregates` + 延迟索引重建 + hint 会计（SQL 对账仅用于测试/非 full hint 路径）；最终 5M `writeTotalMs` 已含收尾。
- 崩溃矩阵：1M/5M 各执行 `write_1/write_25/write_50/write_90/staging_complete` 5 阶段（子进程 exit 99）。全部阶段 `previous_files_preserved=true`，旧 generation 仍可查询；重开 0.44–39.27ms，首个摘要 0.17–0.82ms，完整结构校验 0.53–2.13ms，满足 ≤5s。

### 3.2 真实生产协调器（Release headless，单轮；缓存状态 WARM/UNCONTROLLED）

| 数据集 | 首次总耗时 | 索引耗时 | 派生 Disk | 首条真实结果 | 无变化/自然复扫 | 子进程 | 峰值 RSS | 状态 |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| Dataset A 多生态夹具 | 3.856s | 0.035s | 0ms | 2.739s | 133ms | 13 | 62.7MiB | complete |
| Dataset B 100k 文件 | 4.073s | 0.727s | 81ms | 2.721s | 5ms（严格无变化） | 13 / 0 | 76.1MiB | complete |
| 受控单文件/项目/大文件 | 3.530s | 0.035s | 0ms | 2.635s | 5–6ms 严格无变化；单文件 191ms；单项目 609ms；单大文件 208ms | 13 / 1 / 11 / 1 | 61.5MiB | complete |
| 真实开发目录 `~/Develop/app` | 18.573s | 8.707s | 0.801s | 2.871s | 38ms（严格，0 子进程） | 110 | 310.2MiB | partial（权限 2） |
| 真实 HOME | 62.860s | 44.276s | 2.903s | 2.698s | 19.124s（自然变化，134 子进程） | 206 | 827.6MiB | partial（权限 3） |
| 真实内部盘 `/` | 91.157s | 69.105s | 4.321s | 2.820s | 25.273s（自然变化，134 子进程） | 137 | 1097.5MiB | partial（权限 291、excluded 1） |

对照目标（详见 `22-performance-benchmark.md`）：
- 开发目录首次 18.573s（目标 ≤15s，**FAIL**）；子进程 110（<150 PASS）；峰值内存 310.2MiB（争取 ≤300MiB，**FAIL 轻微**）。
- HOME 索引 37.5s（纯索引工具）/44.3s（协调器；目标 ≤35s，**FAIL**）；完整扫描 62.86s（争取 ≤45s，FAIL）；子进程 206（>200，**FAIL**）；峰值内存 827.6MiB（>450，FAIL）。
- 内部盘 91.157s（目标 ≤60s，**FAIL**）；索引 69.105s；子进程 137（<200 PASS）；峰值内存 1097.5MiB（>500，FAIL）。
- 严格无变化重检：夹具 100k 5ms、受控 5–6ms、开发目录 38ms（均 ≤3s PASS）；真实 HOME/内部盘存在自然变化，分别 19.1s/25.3s，不能冒充严格无变化。
- 首条真实业务结果（真实枚举流 provisional）：受控 2.64–2.72s；真实开发 2.87s、HOME 2.70s、内部盘 2.82s，后端均 ≤3s；真实 Desktop 渲染首帧因锁屏 BLOCKED。

## 4. 索引与内存

- 空间：5M 763,224,064B / 5,000,000 = **145.50MiB/百万**（目标 ≤150 PASS）；1M 144.31，100k 142.12。
- 主要空间来自 `index_file_objects`（meta+身份+大小+mtime/ctime+rep 指针）与 `index_directory_entries`（WITHOUT ROWID (scope_id,dir_id,name)）；目录表/聚合表与稀疏 clone/link 侧表较小。未导出逐表字节分解，列为剩余分析项（见 10-index-storage-analysis.md）。
- 5M 峰值 RSS 396.5MiB ≤500MiB 目标；1M 147.7MiB ≤200MiB；100k 43.0MiB ≤100MiB。
- 真实扫描峰值 RSS：开发 310.2MiB、HOME 827.6MiB、内部盘 1097.5MiB，超出真实目标；主要驻留仍是 Disk/Shared 快照、模块 job 缓存与 SQLite 连接/索引读缓冲、serde/IPC 中间对象；未做 heap 逐对象占比证明。
- 新/旧 snapshot 同时存在成本：扫描期间旧快照保留至发布完成，HOME/内部盘 no-change 复扫仍出现约 0.9–1.35GiB 峰值（旧+新同存/模块重算）；未取得独立 heap 证据，不虚报精确占比。
- 生成回收：staging 发布后按 20k 行分块删除旧 storage key；5M 崩溃矩阵与重建测试通过；未观察到持续增长；30 分钟 soak RSS 稳定性见第 14 节。

## 5. 真实扫描覆盖率与反向对账

| 数据集 | 根/范围 | 索引唯一对象 | 目录 | 符号链接 | 权限失败/排除 | 索引分配 | 共享 | 未知 | 参考条目 | ReferenceOnly | MuxOnly | 身份/大小差异 | 未解释差值 |
|---|---|---:|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 开发目录 | `$HOME/Develop/app` | 663,571 | 66,050 | 7,682 | 2 / 0 | 132,455,477,248B | 25,830,334,464B | 6,806,065,152B | 880,640 | 8 | 0 | 3 / 4 | 15 |
| HOME | `$HOME` | 2,380,230 | 363,880 | 52,225 | 3 / 0 | 235,649,343,488B | 30,475,931,648B | 10,410,852,352B | 2,933,236 | 530 | 0 | 18 / 25 | 573 |
| 内部磁盘 | `/`（同卷，不跨 firmlink） | 3,301,987 | 742,590 | 139,397 | 291 / 1 | 358,583,894,016B | 35,607,683,072B | 12,533,690,368B | 4,375,271 | 1,180 | 153 | 43 / 106 | 1,482 |

说明：
- 开发/HOME/内部盘 coverage 的 `directAllocatedTotalBytes`（177.5GB/279.4GB/420.5GB）是按目录直接条目分配的朴素汇总，**大于**按物理对象去重后的 `accounting.allocatedBytes`（132.5GB/235.6GB/358.6GB）；差额来自硬链接/克隆/同一对象多路径归因，不能相加。真实 accounting `confidence=estimated`（未知/共享/部分克隆保守处理）。
- 参考对账独立实现为 `scripts/cleanup-engine-audit/a3_coverage_report.py` 的 `os.walk+lstat`，不跟随符号链接、停留在根卷、记录权限失败；受控夹具曾达到 reference=30/30、unexplained=0（见 `18-reverse-coverage.md`）。
- 真实参考 walk 在索引构建之后执行（单次，耗时 23–238s），期间系统自然变化产生真实差异。开发目录 15 项样本为 mysql.sock/git fsmonitor IPC 等瞬时文件；HOME 573 与内部盘 1482 项包含系统日志/缓存/socket/应用数据库并发写入，**未逐项证明全部为变化**，因此 `REVERSE_COVERAGE_RECONCILIATION=PARTIAL`，不把差值全部归因于系统变化。
- 内部盘 coverage 目录 742,273 与 index-real 目录 742,590 差异为两个读取时刻/目录索引范围差异，需后续统一。

## 6. 未分类空间 Top100 摘要

完整 Top100 列表在 `evidence/coverage-{develop,home,internal}.json` 的 `top100` 字段（包含 `unclassifiedExclusive` 互斥 Top、`unclassifiedRawDirectories` 原始 Top、文件/目录/项目 Top）。路径启发式分类（marker 项目 + 路径组件）不是规则级资产识别，`未分类` 表示尚未被启发式归类，不等于可清理。

| 数据集 | 未分类分配空间 | 互斥 Top 数 | 原始 Top 数 | Top 未分类样本（已脱敏） |
|---|---:|---:|---:|---|
| 开发目录 | 2,426,032,128B（2.26GiB） | 9 | 100 | `$HOME/Develop/app/go` 1.98GB；`mimoooo` 113MB；`CodeLeveler-r5-1-final` 107MB；`other` 76MB；`ios` 61MB |
| HOME | 39,144,124,416B（36.46GiB） | 97 | 100 | `$HOME/Library` 22.56GB；`.rustup` 5.69GB；`Develop` 2.56GB；`.atomcode` 1.37GB；`.leveler` 1.09GB |
| 内部盘 | 29,659,590,656B（27.62GiB） | 9 | 100 | `/Users` 22.11GB；`/private` 5.17GB；`/usr` 1.13GB；`/Library` 1.11GB；`/opt` 129MB |

## 7. 空间与清理对账

- 物理释放 P01–P20（真实隔离夹具，`r9_physical_release_matrix_test`）：普通文件/目录/空目录/稀疏文件/内部与外部硬链接/最后硬链接/APFS 完整克隆/部分修改克隆/最后克隆/符号链接/隔离-恢复-清空/父子重叠/跨 scope/不可访问/身份变化均通过；APFS 最后克隆保守 freed=0。
- **P17 仅 model 单测**；**P21–P30 未执行**（全局选择/统一计划执行未接线），因此 `PHYSICAL_RELEASE_VALIDATION=PARTIAL`。
- 全局候选模型语义测试：同路径跨模块合并、保护取保守、父目录含受保护子项阻断、keep 阻断、跨 scope/硬链接去重、clone 组、未知共享不报可释放、Smart 文件无 nlink 信息按 unknown 处理。
- 真实扫描的"预计可释放"是 `estimated_reclaimable_bytes`（开发 118.4GB、HOME 214.35GB、内部盘 333.10GB），不是推荐清理量；全局 `eligible/recommended/selected` 真实视图未接入 UI/计划，值为 unknown。计划/执行/隔离恢复仍由既有 fileplans 管线负责，**未**共用全局候选选择作为唯一来源，故 `GLOBAL_SELECTION/ACCOUNTING_CORRECTNESS=PARTIAL`。
- 磁盘已用（约 347GiB）与内部盘索引 allocated（333.96GiB）的差额约 13GiB，可能来自权限/排除目录（291 个权限失败、1 个排除）、系统保留/purgeable/APFS 快照与统计时刻差异；未证明精确闭合，不作清理依据。

## 8. 自动化测试结果

| 范围 | 命令/结果 | 结论 |
|---|---|---|
| `git diff --check` | EXIT 0 | PASS |
| cleanup 全量 | 251 passed / 0 failed | PASS（r21 曾并行加载下 1 次 flaky，单测与全量复跑均 PASS） |
| index 全量 | 77 passed / 0 failed | PASS |
| Tauri lib 全量 | 2253 passed / 5 ignored；新增 global_candidates 单测 4/4 | PASS |
| Tauri cleanup 集成 | 36 passed / 0 failed（a3_incremental 单独复跑 PASS，整套并发一次 flake 后整套复跑 PASS） | PASS |
| 前端 | `tsc --noEmit` EXIT 0；`vitest run` 82 files / 1145 tests；`vite build` 成功 | PASS |
| Clippy | cleanup+index `--all-targets` EXIT 0（99 warnings 记录）；Tauri lib EXIT 0 | PASS（有既有/新增 warning，未清零） |
| Release 构建 | Tauri release test binaries（bench/soak）与 index binary 构建成功；隔离 debug Desktop bundle 构建成功 | PASS |
| 30 分钟 soak | 见第 14 节/`evidence/soak.json` | PASS |

（精确命令、日志摘要在 `evidence/test-summary.json`；`cargo fmt --all -- --check` 存在仓库既有全仓格式差异，未做无关全仓格式化，新增 Rust 文件已单独 rustfmt。）

## 9. Desktop 验收

- 环境事实：`ioreg` 显示 `CGSSessionScreenIsLocked=Yes`；`screencapture` 无法取得可交互桌面画面；AX/System Events 受锁屏/权限限制；未绕过锁屏、未修改 TCC、未自动授予辅助功能权限、未替换 `/Applications/MuxLayer.app`。
- 隔离构建：`tauri build --debug --bundles app --no-sign --ci`，identifier `com.mengmian.agentgate.cleanup-r8-acceptance`，产出 `MuxLayer.app`（295.54MiB；二进制 SHA-256 `b23e77...`），真实进程隔离 HOME 启动存活 3s（RSS 174,256KiB），日志仅 Agent Gateway CLI 未安装提示。
- D01–D40：**0/40，BLOCKED**。没有真实可见窗口/WebView/AX/截图，不能把前端 vitest/store 测试或进程启动当作 D01–D40 通过；测试专用真实 WebView 自动化未实现。
- 因此：`REAL_DESKTOP_BUILD=PASS`，`REAL_DESKTOP_RUNTIME=PARTIAL`，`REAL_DESKTOP_INTERACTION=BLOCKED`，`DESKTOP_D01_D40=BLOCKED`。

## 10. Windows 验收

- `muxlayer-cleanup` 交叉 `cargo check --target x86_64-pc-windows-msvc --offline`：**PASS**（exit 0，有既有 warnings）。
- `muxlayer-index`：**BLOCKED/FAIL**：`libsqlite3-sys v0.40.0` 的 bundled C 编译调用 clang `--target=x86_64-pc-windows-msvc` 缺少 MSVC SDK 头（`stdlib.h` not found）。
- Tauri Windows check：`cargo check --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc --offline --lib` 在离线状态缺 `vswhom v0.1.0`，且同样缺 MSVC SDK：**BLOCKED**。
- 无 Windows VM/原生环境，原生运行与 Windows 验收包未执行：`WINDOWS_NATIVE_RUNTIME=BLOCKED`。

## 11. 30 分钟长稳

- 测试：`cleanup_r9_a3_soak_test::thirty_minute_mixed_stability_soak`（Release，`R9_SOAK_SECONDS=1800`），隔离 TempDir。
- 覆盖：30 次连续无变化、20 次取消/重启（记录取消调用/停止耗时与状态）、100 轮增量文件修改、20 次多 scope 切换、20 次配置变化（大文件阈值/重复阈值/keep_days）、10,000 文件事件突发、持续只读 SQLite 并发查询线程、随机混合修改循环直到 ≥1800s、结束前增量视图 vs 全新全量对象级 dump 对账。
- 结果（`evidence/soak.json`）：实际 **1801s**；混合循环 2768 次；30 次无变化（29 次 skipped，1 次因配置/变化失效合法重算）、20 次取消全部 cancelled（调用 max 0ms、停止 max 7ms）、100 轮增量、20 次 scope 切换、20 次配置变化、10,000 文件突发；并发 SQLite 查询 56,193 次、错误 0；RSS min 25,568KiB / max 48,864KiB / last 38,816KiB，前 1/3 均值 33,657KiB → 后 1/3 均值 37,576KiB（增长 3,919KiB < 32MiB）；FD max 65、子进程 max 2、watcher 2、WAL max 5.47MB；最终增量视图 vs 全新全量对象 dump **parity=true**，所有扫描 completed。

## 12. 独立复审与问题闭环

第一轮独立只读复审（未参与实现）发现 2 个 P1 + 3 个 P2 + 3 个 P3；修复后第二轮复核确认无剩余 P0/P1/P2，仅保留 1 个低置信 P3 边界（nlink 不准确文件系统）。详见 `26-independent-review.md` 与 `27-issue-register.md`：
- REV-01(P1)：增量单链接重命名/移动导致 `delete_orphan_object` 误删仍被引用对象 → 增量 upsert rep 指向刚观察条目 + 回扫条件覆盖 nlink 未知；新增 `scenario_24` 回归，全套增量 29 场景通过。
- REV-02(P1)：Smart 规则缓存失效漏掉嵌套临时文件对目录规则的影响、以及 Saved Application State/Preferences/LaunchAgents/系统 LaunchAgents+LaunchDaemons 到 leftovers 的映射 → 补齐失效映射与回归断言。
- REV-03(P2)：预览 top_files 堆方向错误 → `BinaryHeap<Reverse<TopFile>>` + 乱序大样本回归测试。
- REV-04(P2)：根 `/` 的 top_key 二次裁剪首字符 → 修复 + `/Users` 桶回归测试。
- REV-05(P2)：全局候选源可能混入非 completed/过期 generation → Smart/Large/Dupes 访问器校验 completed + generation 非 stale；manager.current_snapshot 排除 refreshing/stale；Smart 文件候选 `sharing_unknown=true`（新增保守会计单测）。
- REV-06(P3)：delete_subtree 父条目删除 SQL 因先删目录而恒 no-op → 先捕获 (parent,name) 且仅删除 `child_dir_id=root_dir_id` 的条目，防止误删同路径新文件。
- REV-07(P3)：nlink 未知/低信任文件系统下 `representative_entry`/`lookup_identity` 只按 rep 返回 → 记录为剩余边界（不影响执行授权路径）。
- 复审同时提出的其余限制（目录/大文件增量、全局接线）归入 OPEN 项，未假装完成。

## 13. 最终 56 问回答

### 扫描引擎
1. 研究了 2DriveScan、dua-cli、ncdu、WinDirStat、Czkawka、Watchman、Salsa、diskonaut、Syncthing、BleachBit；固定 commit 见 `research/00` 与各分报告。
2. 采用/调整的机制：原生 inventory 单次枚举与身份/覆盖模型、流式有界预览、ChangeSet 依赖映射与输出复用、SQLite 紧凑 schema（scope_id/WITHOUT ROWID/生成列/侧表/延迟索引）、独立实现的内容指纹缓存、只读反向对账与显式未分类/保护语义、事件边界保守全量回退。
3. 拒绝：整库替换为第三方扫描器/树结构、Salsa 全运行时、Watchman 常驻服务、ncdu 压缩文件作为主索引、WinDirStat MFT/管理员路径、BleachBit 弱保护/隐式删除顺序、dua-cli 仅 mtime 的增量信任。
4. 主扫描仅一次基础枚举（`build_full_index`）；模块通过共享 Inventory/索引视图读取；保留 `rawDisk` 计数基准因子为 1.0001（受控）级别，未发现主路径重复递归枚举（但独立旧调试/子进程模块仍保留既有快照逻辑）。
5. 仍存在独立遍历/子进程的路径：Developer 的 `cargo metadata`/项目探测（子进程 110–206 次）、Smart 的已安装应用/运行状态探测与 protected 规则来源、安装器/应用发现探测；它们属于业务分析而非再枚举文件内容（部分项目分析仍会调用外部工具）。
6. 后端首条真实业务结果：受控 2.635–2.739s；真实开发 2.871s、HOME 2.698s、内部盘 2.820s。真实 Desktop 渲染首帧因锁屏无法验证（BLOCKED）。
7. 首批不再等完整索引：FullScanWriter 在真实枚举批次中同步观察 `DirScanEntry` 流，经 150ms 节流发布有界 `ProvisionalPreview`（top dirs/files/projects/cache 类别/计数），`UnifiedStatus.provisional` 在扫描运行中可见，索引提交后清除；不依赖模拟数据/固定延迟。
8. 整盘首次完整扫描（真实协调器）：91.157s（索引 69.105s，派生 4.321s，首条 2.820s）；目标 ≤60s 未达。
9. HOME 首次扫描：62.860s（索引 44.276s，派生 2.903s，首条 2.698s）；纯索引工具 37.476s；目标 ≤45s/索引≤35s 未达。
10. 真实开发目录首次扫描：18.573s（索引 8.707s，派生 0.801s，首条 2.871s，子进程 110）；目标 ≤15s 未达。

### 增量计算
11. 修改 1 个 Rust 项目：受控 12 项目 fixture 中 `affectedProjects=1`、`reanalyzedProjects=1`、`reusedProjects=11`，刷新 + 扫描总耗时 609ms；无关项目输出逐字段相同，fresh full 对账一致。
12. 修改 Workspace 成员影响依赖闭包：已实现项目依赖闭包重用（工作区成员随受影响项目闭包处理）；没有独立 Workspace 级增量测试/实现，跨项目依赖仅基于项目边界/配置文件，真实 Cargo 工作区依赖图未完整建模 → 部分。
13. 修改 1 个缓存文件：Smart 规则级只重执行映射到的规则（如 Homebrew 仅 `smart.cache_generic.v1`；受控单缓存改动测试断言仅相关规则执行，其余复用）；跨日阈值/日期变化会额外失效相关规则，安装/运行状态变化失效对应规则。
14. 修改普通文件是否重建全部 Disk 树：Disk 视图仍由 `derive_inventory_views` 从索引派生（真实 HOME 2.9s/内部盘 4.3s），未实现目录节点级局部补丁；但仅在索引变化后派生，模块层可跳过无关 Heavy 模块（受控单普通文件 191ms，Dev/Dupes/Large 跳过）。
15. 修改大文件是否重新查询全部大文件：Large 模块级受影响重跑（受控单大文件 208ms），共享快照复用；未实现对象级大文件增量，仍重新遍历已索引大文件快照。
16. 修改重复文件重新读取多少内容：持久指纹缓存命中对象不重读；单文件变化只重新采样/哈希该文件并局部更新组（受控单文件变化测试第 2 个文件仅重读 1 个对象，缓存未命中旧算法/身份替换/ctime 变化均失效重读）；组仍执行前全量复核。
17. 无变化扫描是否外部子进程：严格无变化（受控夹具 5ms、100k 5ms、真实开发 38ms）0 子进程；真实 HOME/内部盘因自然变化触发 Dev/Smart，分别 134 子进程。
18. 少量变化是否重新执行全部 Cargo Metadata：否；Developer 项目增量仅对受影响项目执行 `cargo metadata` 等；真实自然变化 HOME 若 ChangeSet 非空仍可能重跑部分项目（134 子进程），受控单项目为 11 子进程、11 个无关项目复用。
19. HOME 自然增量耗时：19.124s（索引 5.177s，派生 2.933s，dev 10.896s，dupes 112ms，smart 111ms，子进程 134）；非严格无变化。
20. 内部盘自然增量耗时：25.273s（索引 7.447s，派生 4.394s，dev 13.270s，dupes 116ms，smart 108ms，子进程 134）。
21. 增量与全量结果是否逐对象一致：受控测试覆盖 29 个增量场景（含重命名/移动、硬链接、批量、权限、损坏/恢复等）、项目增量对账、soak 最终 dump 对比、会计 hint 与 SQL 对账均通过；真实整盘未做逐对象全量对照（权限/自然变化/成本），不能宣称真实整盘逐对象已验证。
22. 完整回退触发：ChangeSet truncated（>8192/边界）、失效子树超限、事件丢失/游标不连续、scope/索引版本不匹配、索引损坏恢复、共享快照不可用/记录截断、强制 full、项目/规则/模块 revision 不匹配、配置/保护变更（对应模块）；小变化不触发。

### 索引与内存
23. SQLite 最大空间占用表：`index_file_objects`（含唯一身份索引）与 `index_directory_entries` 是主占用；目录表、聚合表、稀疏侧表、身份/会计/游标表较小。未导出精确逐表字节分解（剩余分析项；索引总大小实测已达标）。
24. 每百万文件实际占用：142.12 / 144.31 / 145.50 MiB/百万（100k/1M/5M，单库主文件，WAL 峰值 28.9MiB 另计）。
25. 5M 完整构建：27.788s 写入 + 4.501s 收尾 = 32.289s（纯构建；崩溃矩阵执行另计），目标 ≤40s PASS。
26. 收尾真正耗时：5M 收尾 4.501s，主要是延迟索引重建（约 3.9–4.2s 量级）+ 聚合/会计（profiling 观测约 1s 级）；最终证据以 write/finish 实测为准，未把收尾计入写入时间掩盖。
27. 是否仍需加载完整目录树：Disk 派生当前构建完整 `DiskScanSnapshot`（HOME/内部盘 derive 2.9–4.4s）；目录查询/分页已按需从 SQLite 聚合/主键读取，但 Disk 视图尚未改为纯按需懒加载。
28. 最大内存对象：真实扫描主要是旧/新 `DiskScanSnapshot`/`SharedScanSnapshot`、模块 job 缓存（Dev/Dev dupes/smart 结果）与 SQLite 读事务/序列化中间对象；未做 heap 逐对象量化，不能精确给出百分比。
29. 新旧快照同时存在成本：扫描期间旧快照保留至发布锁内替换；HOME/内部盘 no-change 峰值达 964MiB/1349MiB，推断与新旧快照及模块重算并存有关；未隔离测量单因素成本。
30. 长时间运行持续泄漏：30 分钟 soak 最终结果以 `soak.json` 为准（RSS 前后 1/3 均值增长、FD/子进程/watcher/最终 parity 断言通过）；本地短 smoke 30 次无变化 + 20 次取消 RSS ~40–41MiB 稳定。
31. 5M 各阶段崩溃：write_1/25/50/90/staging_complete 全部通过，旧 generation 完整可查询，open 0.46–39.27ms，首摘要 ≤0.75ms，完整校验 ≤2.13ms。
32. 深层损坏是否影响业务数据：索引损坏只在索引缓存内部隔离/重建（v5 迁移不触碰其他业务表）；损坏恢复测试通过；真实运行未对真实数据库注入损坏，未影响用户数据。

### 空间统计
33. 实际扫描卷/目录：开发目录 `$HOME/Develop/app`、HOME `$HOME`、内部启动卷 `/`（APFS firmlink 同卷数据；不跨其它卷/网络/时间机器/辅助卷）。
34. 权限/保护未扫描：开发 2 权限失败/0 排除；HOME 3/0；内部盘 291 权限失败/1 排除（索引工具；协调器 HOME/内部盘权限 3/291，内部盘 excluded 1）。未访问/不跨的其它挂载卷记录在 coverage 的 `otherVolumeSkipped/systemVolumesFirmlinkSkipped`。
35. 逻辑/分配/独占空间：dev logical 133.01GB、allocated 132.46GB、shared 25.83GB、unknown 6.81GB；HOME 300.31/235.65/30.48/10.41GB；internal 458.15/358.58/35.61/12.53GB。"独占"未单列，可用 allocated-shared 近似但不等于清理可释放；estimated_reclaimable 分别 118.40/214.35/333.10GB（estimated）。
36. 共享/未知：见 35；共享含硬链接归属与 APFS clone 组去重，未知含分配未知/可能共享；置信度全部 estimated。
37. 文件统计与卷已用差额：内部盘索引 allocated 约 333.96GiB vs 卷已用约 347GiB，差额 ~13GiB；原因包括不可访问目录/排除项、APFS purgeable/snapshot/元数据/系统保留与统计时刻差异，未精确闭合；不能将差额当可清理。
38. 最大未分类目录：见第 6 节与 `17-accounting-reconciliation.md`；开发 `$HOME/Develop/app/go` 1.98GB 等 9 个互斥 Top；HOME 97 个互斥 Top（`$HOME/Library` 22.56GB 等）；内部盘 9 个互斥 Top（`/Users` 22.11GB 等）。
39. 已发现但尚无清理规则的类别：未分类目录启发式残留、未识别应用数据/开发资产、部分系统/缓存目录、国内应用数据、AI 模型与工具、Docker、Java/Android 等；coverage 仅只读识别，未将其自动变成可清理规则。
40. 当前最大遗漏清理类别：按未分类空间与规则缺口，HOME 为 `$HOME/Library`（22.56GB）等未识别应用/系统数据；内部盘为 `/Users`（22.11GB）及 `/private`（5.17GB）中的未识别应用/开发数据；开发目录为 `$HOME/Develop/app/go`（1.98GB）等未分类开发资产（未拆分到可执行规则）。
41. 同一文件被多个模块选择是否重复计费：候选模型按规范化路径合并、按物理对象（dev/ino/clone 组）去重计费，单测通过；生产 UI/计划尚未接入全局选择，因此实际执行链路尚未证明统一计费。
42. 父目录与子文件重复清理：`GlobalCandidateSet` 合并父目录与子项并阻断含 keep/保护父目录；`create_file_plan` 既有折叠逻辑测试通过；P21–P30 未真实执行，统一全局计划未贯通。
43. 硬链接/APFS Clone 是否虚报可释放：P05–P11 真实实验显示硬链接只计一次、外部硬链接保守 0、完整 clone 只计一次、部分修改/最后 clone 保守 freed=0；会计测试覆盖 clone 组/部分引用 unknown；真实扫描 confidence=estimated，不将 shared/unknown 计入可释放。
44. 推荐/选择/预计释放是否一致可解释：全局模型提供一致字段与保守规则（单测）；真实 UI 未接入全局选择，真实 eligible/recommended/selected 未知；当前预计可释放是会计估算，不代表推荐清理，不能声称三者在真实链路一致。
45. 计划/执行/隔离恢复是否同一候选来源：否。既有 fileplans 管线仍是计划/执行/隔离恢复来源；全局候选视图仅展示/选择状态，未成为执行唯一真相源，因此该门禁为 PARTIAL，留待后续接线。

### 产品验收
46. 真实 Desktop 完成多少项：构建 PASS、隔离进程启动 PARTIAL；D01–D40 实际 0/40，BLOCKED（锁屏/display shield）。
47. 点击扫描到显示首条真实结果：后端真实枚举流 provisional 2.635–2.871s；真实 Desktop 渲染首帧 BLOCKED（无可见窗口）。
48. 扫描中查看/切换/搜索/取消：前端 store/pages 测试与后端 cancel 测试通过；取消反馈调用 0–1ms / 停止最大 7ms（受控/soak），但真实 Desktop 交互无法验证（BLOCKED）。
49. 重启后恢复上次结果：既有持久化恢复/测试通过（Tauri lib/integration），但真实 Desktop 重启交互因锁屏无法验收。
50. 页面长期空白/卡顿/闪烁：无真实可见窗口，不能判断；前端自动化通过，不替代真实 GUI。
51. Windows cleanup/index/Tauri 编译：cleanup PASS（MSVC check exit 0）；index BLOCKED（缺 MSVC SDK，libsqlite3-sys stdlib.h）；Tauri BLOCKED（离线缺 vswhom + SDK）。
52. Windows 原生运行：未执行，BLOCKED（无 VM/原生环境）。
53. 本轮独立复审发现问题：第一轮 2 P1 + 3 P2 + 2 P3（共 7 项，另 1 项低置信边界确认保留）→ 修复 6 项并新增回归；第二轮确认无剩余 P0/P1/P2，仅 1 个 P3 边界保留。
54. 哪些已修复/仍存在：修复见 REV-01..06；仍存在 OPEN 项主要为目标缺口/外部阻塞（目录与大文件对象增量、Workspace/asset、全局 UI/计划、真实性能/内存、真实 reverse residual、Desktop D01-D40、Windows 原生、P21-P30、nlink 低信任边界、Smart 日期/阈值限制等）。
55. 最终证据是否绑定统一候选：是。证据记录生产/测试代码候选 `fe54aad...`（tree `624085...`）与二进制哈希/前端资产哈希；后续仅审计脚本/文档提交，未改运行时或测试源码（详见 `30-git-and-cleanup-ledger.md`）。需要说明生产实现提交 `2852d7e` 与测试补充 `fe54aad` 同属代码候选，审计脚本 `ae90840/1d53420/1f25742` 仅影响只读覆盖工具。
56. 是否满足进入 Batch B：**PARTIAL**。可复用的共享 Inventory、v5 索引/恢复、流式预览、项目/规则/指纹增量与候选模型可进入 Batch B 基础；但全局计划接线、对象级目录/大文件增量、真实性能/内存、反向对账残余、Desktop D01–D40、Windows 运行与 P21–P30 仍是阻塞项，不能宣称无条件就绪。

## 14. 未完成项与限制（必须保留）

1. 对象级增量未覆盖 Directory Disk 树节点、Large 文件对象、Workspace/Repository/Asset 完整依赖图；当前为模块/项目/规则/指纹组级复用。
2. 全局候选未贯通 React 动态选择 → 统一计划 → 执行/隔离恢复；P21–P30 未执行，P17 仅 model 单测。
3. 真实 scan 性能/内存未达目标：开发 18.57s/310MiB；HOME 62.86s/828MiB/索引44.3s；内部盘 91.16s/1098MiB；HOME 子进程 206>200。
4. 真实反向对账残余未完全解释（dev 15; HOME 573; internal 1482）且只跑了 1 轮、无冷缓存、独立参考仅固定路径启发式。
5. Desktop：锁屏导致 D01–D40 0/40 BLOCKED；未实现测试专用真实 WebView 自动化。
6. Windows：index/Tauri 编译受 MSVC SDK/离线依赖阻塞；无原生运行。
7. Smart 规则缓存对跨日/跨年龄阈值的无事件变化只在 day bucket 变化时失效；未覆盖所有时间边界。
8. nlink 未知/错误文件系统上 `representative_entry`/`lookup_identity` 仅按 rep 路径/计数，低置信边界保留。
9. staging/旧 generation 清理分块删除；5M 崩溃矩阵重开最慢 39.27ms 可接受，但超大库清理成本未做独立基准。
10. 30 分钟 soak 覆盖声明见第 11 节结果；真实桌面进入/离开窗口、IPC 渲染相关项因锁屏未执行。

## 15. Batch B 准备状态与证据索引

- 可复用输入：v5 紧凑索引与恢复/崩溃证据、流式预览后端、项目/规则/指纹增量、候选模型与只读 coverage/Top100 数据、回滚与物理释放 P01–P20。
- 需要 Batch B 继续：全局选择接线与 P21–P30、对象级目录/大文件/Workspace 增量、真实性能/内存优化、真实 Desktop D01–D40、Windows index/Tauri 原生、残余 reverse reconciliation。
- 结构化证据：`evidence/`（candidate、storage-benchmarks、crash-recovery-matrix、coordinator-*、index-real-*、coverage-*、physical-release、desktop-environment、windows-results、soak、test-summary、acceptance-gates）。
- 源码研究：`research/00–13`。主题文档：`00`–`30` 各文件。

## 16. Git 与资源清理

- 本地 `cleanup-engine-r9` 已提交生产/测试代码与审计脚本；main `4aa588c` 未修改；未 push/tag/release/合并/替换安装应用。
- 真实用户目录只读；破坏性实验只在隔离 `/private/tmp/muxlayer-r9-*` 与 owned TempDir；临时数据库/夹具在归档证据后清理；未提交大型 DB、真实文件内容或敏感截图。
- 最终证据与文档单独提交（不改运行时/测试源码）；提交哈希见 `30-git-and-cleanup-ledger.md`。
