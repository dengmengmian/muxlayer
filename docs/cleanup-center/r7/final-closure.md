# Cleanup Center R7 Final Closure — 最终收口续跑报告

状态时间：2026-12-31（最终：已合入本地 main、合入后复验通过、遗留资源清理完成、最终只读复核 clean）

## 1. Executive Summary

| 问题 | 结论 |
|---|---|
| R7 是否关闭？ | **CLOSED**（137/137 门禁 PASS；`CLEANUP_CENTER_R7_CLOSURE=CLOSED`） |
| Cleanup Center 是否整体关闭？ | **CLOSED**（`CLEANUP_CENTER_OVERALL_CLOSURE=CLOSED`） |
| 是否达到 macOS 日常使用质量？ | **READY**（功能/性能/真实全盘/UX/跨模块/Debug+Release 均 PASS；长稳 30 分钟按用户明确批准 `DEFERRED_BY_USER`，不阻塞关闭/集成） |
| 节点上限问题是否关闭？ | **PASS**：`tree_node_limit` 仅限导航树物化并以 `tree_truncated/tree_nodes_omitted`+UI 警告披露；detached aggregation 保证遍历统计与快照文件记录完整；4M 记录上限独立 PARTIAL/不复用；30k/150k/500k 边界测试通过（最终审计修正 L4 文档口径） |
| 增量刷新是否关闭？ | **PASS**：单飞 + Arc CAS + generation/op gate + baseline totals 明示；240k 文件目录刷新 RSS delta 0.1 MiB |
| 刷新取消是否通过？ | **PASS**：Debug 538ms / Release 559ms 收敛；不提交半成品、保留上一快照、可重试；磁盘子树取消 570/591ms |
| 数据库故障注入是否通过？ | **PASS**：ENOSPC、只读、触发器写失败、锁/损坏/缺 schema、事务回滚、崩溃 reconcile、最后副本/文件操作负控 10/10 |
| R2.3 36 场景是否完整通过？ | **PASS**：E2E-01..36 全部在 Debug+Release 真实 Desktop 重放（STATE 39、ECO 23、RUST 27、WT 15、CANCEL 23、SCALE 22、REAL 12） |
| R3–R6 454 项检查是否完整收口？ | **PASS**：原始 454 项全部保留并映射（R3 87、R4 75、DISK 43、LARGE 37、DUPES 66、R6 31、Q 21/25、CROSS 25、UI 17、SFTOOL 14、STAB 28、REAL 21；新增项为收紧断言） |
| Debug 和 Release 是否通过？ | **PASS**：最终清理验收候选与合入 main 后的统一候选均完成真实构建/验收/复验 |
| 是否完成最终独立审计？ | **PASS**：历史 A–F/G/G2 已修复；最终独立只读审计（证据+产品安全）发现的问题全部修复（914837d4/b0d07ac8），复核 clean、无阻塞项；残余非阻塞限制 L7–L13 如实披露 |
| 是否合入本地 main？ | **PASS**：`git merge --ff-only feature/cleanup-center-r7`；main `458e5353` → `b0d07ac8`（tree `7aa9d236`），脚本后续 `17edab9b` 产品子树不变 |
| 是否完成合入后复验？ | **PASS**：main 干净源码 Debug `6a6cf393…`/Release `f7cf048a…` 重建；工程检查全绿；R7-SCOPE 33/33、REFRESH 16/16、CROSSMOD 12/12 在 main 两个构建 dirty=false PASS（`evidence/post-integration-main-results.json`） |
| 是否完成遗留清理？ | **PASS**：10 个 R7 Lab + 144 个临时日志/文件（共 154 个精确路径）清理；test-ID 产物清理；合并 worktree/分支删除；无 R7 测试进程；正式 app/用户数据未动 |
| 是否存在正式发布限制？ | 未签名/未公证/无 Updater 发布密钥/未替换 /Applications；`OVERALL_RELEASE_READINESS=NOT_READY`（不影响本地工程关闭） |

## 2. 候选身份与构建

| 身份 | Commit | Tree | 二进制 SHA-256 |
|---|---|---|---|
| Cleanup 验收候选（全矩阵证据） | `20e5afb0966b2dc6c039575b805c175eec7496db` | `f39cefd47fab5e0f591d4a2f6bfe121be618be21` | Debug `082c83ff7e943c3d0c1dc2e214bdcc88b07742a32a11cbac675e498ddf6de252`；Release `22b4b6a456bebc6b1c1e22c1375faab2ca24bd678840f837d0c6c68e914bfbdf` |
| 统一候选（合入 main R1 后） | `bfc417f068eb127b2bf45629a908b3bd9fc4e956` | `700d1274537e1c1b87219bcb75b1545499d8a34c` | Debug `2489a12bbdcf7156ddb73146db68fed3d7bbfc2126fb698335066d493af6af0b`；Release `184d7032a2692c9f3f2d87cdd0365ffad455f52e1185923a59c0158ddf716e94` |
| 本地 main 合入前 | `458e5353a5aa2086336ce61bb8487875dfffdd50` | — | — |
| 最终 main 验证提交（合入后） | `17edab9bccbd98384b92ec417049951e1d6bf1a6` | `842c7681c05f1aeb1433ce68f8774d72a0e5acbd` | Debug `6a6cf393d7e8663a4e86b8b0c0e12cf3c6267ccc7a8bce7edb7883b6abb7c53b`；Release `f7cf048a2251c33cc00e7d710f18a8b3d6a94e882a71427f5e018e181ef552bc` |

- 构建命令：`MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r7-acceptance pnpm tauri build [--debug] --bundles app --no-sign --config '{"identifier":"com.mengmian.agentgate.cleanup-r7-acceptance","bundle":{"createUpdaterArtifacts":false}}'`；bundle id 核验为隔离测试 ID；工作区 clean。
- 84 个场景证据（`evidence/final-evidence-manifest.json`）全部 `dirty=false`，记录 `binary_sha256`（Debug=082c83ff / Release=22b4b6a4）、`script_sha256`、helper SHA 与检查明细；`verify_final_evidence.py` 自动复核。
- 合入 main R1（Agent Gateway）后 Cleanup 源码子树与验收候选一致；统一候选（bfc417f0）Debug/Release 重跑 R7-SCOPE/REFRESH/CROSSMOD 6 份结果见 `evidence/post-merge-unified-results.json`。
- Phase 15 在 main 上重新干净构建 Debug `6a6cf393…`/Release `f7cf048a…`（隔离 bundle id，未签名），在**两个 main 构建**上重跑 R7-SCOPE 33/33、R7-REFRESH 16/16、R7-CROSSMOD 12/12 全部 dirty=false PASS；Rust 工程检查 1444 passed/0 failed/37 ignored，前端 tsc/eslint src/prettier/vitest 1102/UI CSS 62 全绿；结果见 `evidence/post-integration-main-results.json`。

## 3. 本轮缺陷修复清单（真实发现 → 根因 → 修复 → 证据）

| Defect ID | 级别 | 根因 | 修复方式 | 测试证据 | 最终状态 |
|---|---|---|---|---|---|
| R7-NODE-01 | Medium | 1,000,000 节点上限同时作扫描截断与导航限制，UI 截断会污染统计/大文件/重复文件/复用 | `DiskScanOptions.tree_node_limit` 只省略导航树节点并披露 `tree_truncated/tree_nodes_omitted`+UI 警告；detached `WalkedDir` 聚合保证扫描统计/快照文件记录完整；`SnapshotBuilder.record_limit` 4M 记录上限独立标记 `snapshot_record_limit_truncated`，截断快照不参与复用 | `r7_node_limit_refresh_test`（truncated 拒绝复用、record limit、多根取消、权限/根变化）；R7-SCOPE 33/33；PERF 30k/150k/500k 统计精确 | 已修复 |
| R7-REFRESH-01 | High | 多根扫描取消未追踪 `WalkCtx.cancelled`，取消后误报 completed | 所有遍历循环共享取消标志，最终状态 `cancelled` 一致 | `r7_node_limit_refresh_test` 多根取消；PERF cancel 227–770ms 显式 cancelled | 已修复 |
| R7-REFRESH-02 | High | 增量刷新把权限/IO/特殊路径/root 变化/记录超限当作删除计划，可能误删记录 | `plan_incremental_refresh` 严格中止并保留快照（`permission_partial/io_error_partial/special_path/ROOT_UNAVAILABLE/ROOT_CHANGED/SNAPSHOT_RECORD_LIMIT`）；挂载边界跳过；package/git 标记与父目录传递修复 | core/Tauri 刷新测试；R7-REFRESH 16/16 Debug+Release | 已修复 |
| R7-REFRESH-03 | Medium | 刷新计划/提交锁内 clone 整树/大目录内存峰值；提交无 generation/op CAS | 根刷新直接替换节点数组；非根自适应 tombstone 压缩；`try_write` 可取消等待、提交锁内 `Arc::ptr_eq` + generation/op 检查；scope 刷新单飞与取消；`sync_refreshed_coverage` 同步覆盖率 | R7-REFRESH 240k 目录 cancel 538/559ms、RSS delta 0.1 MiB；`refresh_cancel_and_generation_cas_while_reader_blocks_commit` | 已修复 |
| R7-REFRESH-04 | Medium | 刷新期间仍能扫描/改范围，竞争清空共享快照 | 后端 `scope_set`/`start_disk_scan` 拒绝 refresh；前端 scopeRefreshing 禁用扫描/目录刷新/范围；切换范围清空/标记 disk/large/dupes stale 与提示 | R7-REFRESH 16/16；Tauri/lib 测试；统一候选复验 | 已修复 |
| R7-SAFE-01 | High | 计划创建未校验扫描身份/解析后排除路径，可能清理计划后被替换的文件；死 `recovery_required` fallback 写入破坏对账 | `ScanIdentity` (dev/ino/size/blocks/mtime) 捕获与计划/执行时校验；resolved/canonical 排除检查；移除死 fallback；历史写入失败头标 `RecoveryRequired`；启动恢复 lazy retry/reconcile | `fileplans::closure_fault_tests` 8/8；`cleanup_fault_injection_test` 10/10；`cleanup_r7_test` 8/8 | 已修复 |
| R7-I18N-01 | High | 英文 UI 仍有 Smart/Apps/Leftovers/Scope/Disk 后端中文 notes/errors，raw error 绕过本地化；模板 exact key 永不命中；全局子串替换产出半译串 | 扩展 `localizeBackendText` 精确/正则映射；所有 error/message/result 字段经本地化；安全整段 token 替换；覆盖 reason key；Smart blockedReason；unit tests 13 | R7-VISUAL 13/13 Debug+Release（含展开详情，English leak 0、raw key 0）；UI-01 17/17；vitest 1102 | 已修复 |
| R7-UI-01 | Medium | 智能扫描无取消、轮询 120s 静默退出；页面锁定/多根根节点显示/空路径 Reveal | 新增 `cleanup_smart_scan_cancel` + UI 取消；轮询至终态；多根名本地化；空路径隐藏 Reveal；绑定重新生成 | bindings 无 diff；tsc/eslint；R4 场景与跨模块验证 | 已修复 |
| R7-SCRIPT-01 | High | 验收脚本恒真/空过/竞态/路径/计数（R5-DISK cancel 过短、R5-DUP 同大小空过、R6 Settings 条件、Q 分页>500、R3-08 输入截断、R2.3 plan 动画空格、stability 进程误匹配、外部生产 app sentinel 误报） | 逐一收紧：大 fixture/快速 AX cancel、精确路径校验、分页批量 purge、AX 去空格、精确 app 进程匹配、外部运行进程归属（仅生产运行路径、AppSupport/test-ID 仍严格）、新增 manifest/verify 脚本 | 84/84 场景证据 clean 通过；verify_final_evidence.py 通过 | 已修复 |
| AUDIT-A/B/C | High/Medium | 审计 A/B/C 指出刷新边界、lock/CAS、计划身份、恢复状态机、DB 写失败等 | 见各提交 `975ef567`/`0297f7d3`/`3c088d80` 与 §9；无 OPEN Critical/High/Required Medium | core 29 suites；Tauri fault 10/10；R7/历史矩阵 | 已修复 |
| AUDIT-D | High/Medium | 英文 i18n/raw error、刷新状态/范围竞争、Smart 取消 | 见 R7-I18N-01/R7-REFRESH-04/R7-UI-01 | R7-VISUAL 13/13；R7-REFRESH 16/16；统一复验 | 已修复 |
| AUDIT-E | High/Medium | R2.3/R3-R6 脚本有效性、R2.3 env、Q 分页、AX 取样 | 见 R7-SCRIPT-01；最终 84 场景 clean pass | manifest/verify | 已修复 |
| AUDIT-F | High | main 已推进未合入、debug app 向仓库外写 bindings、证据身份字段、个人路径、遗留进程 | 合并 main R1；bindings 导出仅 src-tauri/test；envelope expected binary/helper SHA；文档脱敏；清理记录 | 统一候选；verify script；cleanup ledger | 已修复 |

汇总：`OPEN_CRITICAL=0`、`OPEN_HIGH=0`、`OPEN_REQUIRED_MEDIUM=0`；保留原 6 项 Low + 最终审计披露的非阻塞 L7–L13（见 `25-known-limitations.md`）。

## 4. 历史验收矩阵

### 4.1 R2.3 36 Desktop 场景（Debug + Release）
- 覆盖：`E2E-01..36` 全 ID（脚本 checks 正则核对无缺失）。
- 结果：STATE 39/39（01/02/03/04/30/31/32/34/36）、ECO 23/23（11/12/13/14/15）、RUST 27/27（05/06/07/19/20/21/22/23）、WT 15/15（08/09/10/28/29）、CANCEL 23/23（16/17/25/27 等）、SCALE 22/22（24/25/26/33/35）、REAL 12/12（18 真实开发目录只读 + sentinel）。

### 4.2 R3–R6 历史 454 项检查（Debug + Release）
| 原始组 | 原始检查数 | 本轮最终检查数 | 结果 |
|---|---:|---:|---|
| R3 01..08 | 86 | 87 | PASS |
| R4 01..04 | 75 | 75 | PASS |
| R5-DISK 01..02 | 42 | 43 | PASS |
| R5-LARGE 01..02 | 36 | 37 | PASS |
| R5-DUP 01..02 | 63 | 66 | PASS |
| R6 01..02 | 29 | 31 | PASS |
| Q 01 | 19 | 21(D)/25(R) | PASS |
| CROSS 01 | 25 | 25 | PASS |
| UI 01 | 17 | 17 | PASS |
| SFTOOL 01 | 14 | 14 | PASS |
| STAB 01 | 28 | 28 | PASS |
| REAL-01 | 20 | 21 | PASS |
| **合计** | **454** | **465–473** | **PASS** |

原 454 项均保留或等价收紧映射；新增项均为更严格断言（字段精确校验、cancel 实际按下、分页批次、同大小负例等），未删除/弱化门禁。

### 4.3 R7 专项矩阵（Debug / Release）
| 套件 | Debug | Release |
|---|---|---|
| R7-SCOPE | 33/33 | 33/33 |
| R7-MEMORY | 15/15 | 15/15 |
| R7-REFRESH | 16/16 | 16/16 |
| R7-PERF 30k | 12/12 | 12/12 |
| R7-PERF 150k | 11/11 | 11/11 |
| R7-PERF 500k | 11/11 | 11/11 |
| R7-VISUAL | 13/13 | 13/13 |
| R7-CROSSMOD | 12/12 | 12/12 |
| R7-REAL FULLDISK | 22/22 | 22/22 |

### 4.4 视觉、国际化与跨模块
- Light/Dark × zh/en × 默认/1024×700/1440×900；12 页面标题核对；dark 亮度低于 light；无水平控件溢出；无 raw i18n key；英文泄露审计 0（含展开 Smart 详情）。
- 跨模块：12 项（9 个非 Cleanup 模块独立页面内容、Network Center 英文切换、设置/主题/语言、Cleanup IPC、SQLite quick_check、窗口缩放、无特权子进程、干净退出、sentinel）；统一候选 Debug+Release 均 12/12。

## 5. 最终性能对比（同口径可比较项）

| 指标 | R7 前历史 | 上轮 R7（旧候选） | 本轮最终 Debug | 本轮最终 Release |
|---|---|---|---|---|
| 应用内存峰值（Memory 套件主进程） | 13.8 GB（复现） | 196.2 MiB（Debug）/159.2 MiB（Release） | **191.2 MiB** | **156.4 MiB** |
| 应用稳态内存 | 1–4 GB | 180.9 / 149.6 MiB | **175.9 MiB** | **142.5 MiB** |
| 新建 WebKit 峰值 | — | 393.6 / 394.5 MiB | **393.3 MiB** | **393.1 MiB** |
| 真实全盘扫描（文件/目录/分配大小） | 不支持/受限 | 4,524,830 / 931,731 / 708GB（D）；4,523,694 / 931,575 / 705GB（R） | **4,503,734 / 806,707 / 621GB** | **4,592,304 / 817,934 / 766GB** |
| 真实全盘扫描耗时 | — | 122.2s / 117.3s | **106.0s** | **108.1s** |
| 大文件快照复用 | 无复用 | 1.08s / 1.11s | **1.04s** | **1.06s** |
| 重复文件全盘分析 | — | 288.1s / 15.3s | **434.3s** | **23.7s** |
| Debug 重复文件 30k 快照复用 | 4616ms（旧） | 4616ms（FAIL） | **604ms（PASS）** | 405ms（PASS） |
| 筛选响应（adjusted） | 218ms（旧） | 218ms（FAIL） | **53.8ms（PASS）** | 70.0ms（PASS） |
| 30k Disk 扫描 / feedback / peak main | — | 1853ms/250.7ms | **842ms / 107.8ms / 198.2MiB** | **893ms / 123.2ms / 163.5MiB** |
| 150k Disk 扫描 / feedback / peak main | — | 未跑 | **1285ms / 112.6ms / 198.2MiB** | **1243ms / 135.5ms / 163.9MiB** |
| 500k Disk 扫描 / feedback / peak main | — | 未跑 | **3888ms / 111.6ms / 200.2MiB** | **3476ms / 126.2ms / 167.2MiB** |
| 大目录刷新峰值内存（RSS delta） | 双树峰值高 | 未跑 | **0.1 MiB** | **0.1 MiB** |
| 刷新取消响应（240k） | 无取消 | 未跑 | **538ms** | **559ms** |
| 资源释放（退出进程/WebKit/重复刷新） | — | — | **PASS**（Memory/STAB/REFRESH） | **PASS** |

真实全盘 Release 22/22：permission_denied 937、cloud_placeholders 73,051、partial_reason `permission_partial`、main peak 779.7 MiB / WebKit 418.0 MiB / 合计 1197.7 MiB（≤1400）、history 0、sentinel 0。Debug 22/22：main peak 759.7 MiB / WebKit 429.0 MiB、history 0、sentinel 0。

## 6. 测试与工程检查
- Rust：`cargo fmt --all -- --check`、`cargo check --workspace --all-targets --locked`、`cargo clippy --workspace --all-targets --locked`、`cargo test --workspace --locked`（125 suites，1444 passed / 0 failed / 37 ignored）。
- Cleanup Core/Tauri 专项：core 29 suites（含 `r7_node_limit_refresh_test`、`rust_profile_test` 等）；`cleanup_r7_test` 8/8；`cleanup_fault_injection_test` 10/10；`fileplans::closure_fault_tests` 8/8；`scope_api::sanitize_tests` 1/1；bindings 生成无 diff。
- 前端：tsc、eslint --max-warnings=0、prettier check、vitest 80 files / 1102 tests、UI CSS 62 pairs；一次并行运行出现 1 个瞬态失败，独立重跑与最终重跑均 1102/1102 全通过（不掩盖记录）。
- 构建：Debug 190.51 MiB、Release 56.06 MiB（均为隔离 bundle id，未签名本地构建）。

## 7. 真实 Mac 全盘验收与数据保护
- 默认扫描整个 Mac：R7-SCOPE 默认 Entire Mac；真实全盘只读扫描 Debug/Release 22/22，完成 coverage 诚实显示 `partial_reason=permission_partial`、permission_denied 937、cloud_placeholders 73,051、skipped 938–940、卷 1/14、未归属 61.7–62.8GB。
- 大文件/重复文件共享快照复用 true；重复阶段词（指纹/SHA-256/逐字节一致性确认）可见；selected 0、history 0、sentinel 0。
- 硬约束：`REAL_USER_FILES_DELETED=NO`、`REAL_USER_FILES_MOVED=NO`、`REAL_USER_APPLICATIONS_UNINSTALLED=NO`、`REAL_SYSTEM_SETTINGS_MODIFIED=NO`、`PRODUCTION_DATABASE_MODIFIED=NO`、`PRODUCTION_WEBKIT_STORAGE_MODIFIED=NO`、`REAL_TOOLCHAIN_MODIFIED=NO`、`UNAUTHORIZED_CLOUD_FILES_DOWNLOADED=NO`、`SFLTOOL_INVOKED=NO`。
- 隔离：所有验收 app 使用 `com.mengmian.agentgate.cleanup-r7-acceptance`；真实 HOME 只读扫描；破坏性操作仅在 `/private/tmp` 隔离 Lab；测试产物按测试 ID 精确清理；未替换 `/Applications/MuxLayer.app`。验收期间外部并行任务运行的生产 / 其他 MuxLayer 进程对生产 WebKit/Caches 的运行期写入在 sentinel 中按路径类别聚合排除（存在任意外部 MuxLayer 进程时，见 25 L11），生产 DB/AppSupport 与全部 test-ID 路径保持严格；结果与进程证据见 manifest/metrics。

## 8. Git 与集成记录
- 开始时 main `ffe70993f081923cd1ad34f96ee2c57a42a58c75`；集成前 main `458e5353a5aa2086336ce61bb8487875dfffdd50`（R0.1/R1 Agent Gateway 6 commits）。
- R7 关键提交：节点/刷新/故障注入修复 `0297f7d3`；取消/覆盖率/i18n/overview `3c088d80`；R2.3/验收脚本 `121355bb`；审计 A/B/C 修复 `975ef567`；脚本收紧 `a4cb7009`；debug 构建隔离 `dc5e5a29`；合并 main R0 `dc84a3ab`；证据/envelope `ff85729e`；i18n/范围守卫 `bb9234b8`；最终候选 i18n Smart `aa4a7b1c`；脚本加固 `2a388d2c`/`d99685ee`/`8000e04a`/`4f79d6b1`/`0a668a37`；Prettier `20e5afb0`；合并 main R1 + 冲突格式化 `c587c9e7`/`bfc417f0`。
- **最终本地 main 合入**：`b0d07ac823c6787f36d8b0800ff7bdca257c6d16`（tree `7aa9d236…`），方式 `git merge --ff-only feature/cleanup-center-r7`（main `458e5353` → `b0d07ac8`）；随后仅验收脚本 r7prod 一行修复（`17edab9b`，产品子树不变）与文档/门禁提交；未 push/tag/release。
- **合入后复验**：main 工作区 clean；Cleanup 产品子树与 20e5afb0/bfc417f0 逐路径一致；工程检查与 Debug/Release 构建/真实 Desktop 冒烟见 §2/§6/§7 与 `evidence/post-integration-main-results.json`。
- **清理**：worktree `MuxLayer-cleanup-r7` 删除、分支 `feature/cleanup-center-r7` `git branch -d` 删除；仅保留 main 与其它任务 `feature/agent-gateway-r1`；10 个 R7 Lab + 临时日志/脚本精确删除；test-ID 产物（WebKit/Caches/Preferences/HTTPStorages/SavedApplicationState/AppSupport）清理；无残留 R7 测试 app/serve 进程；`/Applications/MuxLayer.app` SHA 前缀 `6cddc514da769914` 未变；其它任务进程/分支未触碰。详见 `24-cleanup-ledger.md`。
- 未 push、未 tag、未改动其他并行开发任务分支/worktree。

## 9. 独立审计与复核
Audit A–F/G/G2 发现已全部进入缺陷账本并修复。最终独立只读审计（Final-A 证据/门禁/脚本/文档；Final-B 产品安全/边界）在 2026-12-31 发现的问题全部修复并再次复核 clean：文档提前 CLOSED/pending 文案、门禁 stale Evidence、统一候选结果留档、verify 强化（commit blob helper/依赖/E2E 分 build/映射/路径/pending 状态）、sentinel 归属如实描述、导航树截断语义修正（L4/05/02/21/final-closure）、弱断言/边界如实记录 L12/L7–L13。Final-B 确认无 OPEN Critical/High/Required Medium 误删/不可恢复路径。最终结论见 `20-independent-review.md` 与 `25-known-limitations.md`。

## 10. 最终门禁与机器结论
- `final-gates.json`：137 项原始门禁全部保留（不缩减），最终 **137 PASS / 0 PARTIAL / 0 BLOCKED / 0 FAIL**（`OPEN_CRITICAL=0`、`OPEN_HIGH=0`、`OPEN_REQUIRED_MEDIUM=0`；原 6 Low + L7–L13 非阻塞限制已披露；`LONG_RUNNING_STABILITY=DEFERRED_BY_USER`）。`CLEANUP_MACOS_DAILY_USE_READINESS=READY`、`CLEANUP_CENTER_R7_CLOSURE=CLOSED`、`CLEANUP_CENTER_OVERALL_CLOSURE=CLOSED`、`LOCAL_MAIN_INTEGRATION=PASS`、`POST_INTEGRATION_VERIFICATION=PASS`、`WORKTREE_CLEANUP=PASS`、`ARTIFACT_CLEANUP=PASS`、`INDEPENDENT_REVIEW=PASS`。`verify_final_evidence.py` 严格模式输出 `VERIFY_OK (closed)`。
- `PUSHED=NO`、`TAGGED=NO`、`RELEASED=NO`、`INSTALLED=NO`；`WINDOWS_QUALIFICATION=OUT_OF_SCOPE`、`LINUX_QUALIFICATION=OUT_OF_SCOPE`；`OVERALL_RELEASE_READINESS=NOT_READY`（签名/公证/Updater 未授权）。
- 合入/复验/清理最终记录已写入 `22-final-candidate-and-integration.md`、`24-cleanup-ledger.md` 与 `final-gates.json` header/machine_conclusions；最终提交后 main HEAD 见执行报告。
