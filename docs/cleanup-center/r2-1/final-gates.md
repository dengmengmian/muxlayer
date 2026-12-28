# R2.1 最终门禁

判定基准：可在本地隔离/真实只读环境完成并有证据的核心门禁才 PASS；未能完整覆盖或仅部分实测标 PARTIAL，未执行不伪造。所有 gate 证据路径：

- 核心代码：`crates/muxlayer-cleanup/`（src + tests）、`src-tauri/src/cleanup/`、`src/store/cleanup.ts`、`src/pages/cleanup/`、`src/lib/cleanupFormat.ts`、`src/lib/i18n/messages/cleanup.ts`
- 本地忽略证据：`docs/dev/cleanup-center-r2-1/evidence/`（快照/工具链/manifest/截图）、`docs/dev/cleanup-center-r2-1/progress.md`
- 说明文档：`docs/cleanup-center/r2-1/*.md`

## A. 工程与研发边界

| 门禁 | 状态 | 判定/证据 | 对集成/发布的影响 |
|---|---|---|---|
| BASELINE_VERIFIED | PASS | baseline.md：仓库/HEAD/tree/工具链/分支/测试基线 | 无 |
| R2_HISTORICAL_EVIDENCE_REVIEW | PASS | baseline.md 历史复核表；R2 文档与实际代码/本轮实验交叉核对，不足处列明 | 无 |
| EXISTING_ARCHITECTURE_REUSE | PASS | 全部在 cleanup crate/manager/现有 UI 内演进，未建第二套扫描器/计划器/保护器 | 无 |
| INDEPENDENT_IMPLEMENTATION | PASS | 仅 Rust 标准库/已有自研/官方工具；无第三方清理源码/规则库/CLI | 无 |
| THIRD_PARTY_CLEANER_FREE | PASS | 未引入 Lemon/Pearcleaner/Mole/Agentdisk/cargo-sweep/Worktrunk/Kondo 等 | 无 |
| DEPENDENCY_AND_LICENSE_AUDIT | PARTIAL | 未新增依赖（core 仍 serde/serde_json/walkdir/rustix/tempfile-dev；前端/tauri 无新包）；未跑 cargo deny/license 全量清单 | 不影响本地集成；正式发布前补全依赖许可证/CVE 审计 |

## B. 扫描安全

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| RUSTUP_INCIDENT_REVIEW | PASS | safety.md 复盘：rustup proxy + 项目 rust-toolchain + 未固定/未禁装导致安装及 stable 链接异常；本轮隔离复现 rustup 写 settings.toml | 无 |
| TOOLCHAIN_RECOVERY_VERIFICATION | PARTIAL | 当前工具链集合/`stable→1.95.0`/settings hash 与 R2 基线一致且全程未变；无 R2 事发前组件级快照，不能证明字节级恢复 | 不阻断本地集成；属于历史证据缺口 |
| ALL_EXTERNAL_PROBES_AUDITED | PASS | safety.md 探针清单：Rust/Git/Go/Node/npm/pnpm/yarn/corepack/uv/Python/Swift/Xcode 全部列明 cwd/env/写入/网络/结论 | 无 |
| READONLY_SCAN_CONTRACT | PASS | 直接执行工具链 bin/cargo；离线；Git 关闭 fsmonitor/hooks/untrackedCache/auto gc；无项目脚本；只读契约与代码一致 | 无 |
| UNTRUSTED_PROJECT_PROTECTION | PASS | tests/safety_test.rs（缺失工具链/构建脚本 spy/rustc wrapper spy/fsmonitor/preinstall/Python sitecustomize）全绿；真实 9.9.9 未安装 | 无 |
| NO_UNAUTHORIZED_PROJECT_MUTATION | PASS | 隔离整树 hash/mtime/inode 无变化；真实目录 before/after 差异仅外部构建/本轮构建/证据落盘，无扫描写入 | 无 |
| NO_UNEXPECTED_TOOLCHAIN_CHANGE | PASS | 真实扫描前后 toolchains 目录/settings hash+mtime 不变；隔离缺失工具链 fail-closed | 无 |
| NO_UNEXPECTED_NETWORK | PASS | CARGO_NET_OFFLINE/--offline、npm --offline、COREPACK/YARN/UV 禁网、GIT_PROTOCOL_FROM_USER=0/GIT_SSH_COMMAND=false；环境 spy；测量边界（未做内核抓包）已披露 | 无阻断；发布前可用网络沙箱复验 |
| NO_UNEXPECTED_DEPENDENCY_INSTALL | PASS | 隔离 fake HOME/CARGO_HOME/RUSTUP_HOME 空目录保持空；项目无 node_modules/.venv 安装 | 无 |
| NO_UNEXPECTED_SCRIPT_EXECUTION | PASS | spy 标记 BUILD_SCRIPT_RAN/RUSTC_WRAPPER_RAN/FSMONITOR_RAN/Node preinstall/Python 自定义均未触发 | 无 |
| EXTERNAL_COMMAND_CANCELLATION | PASS | proc 取消轮询 10ms、自有进程组 KILL、800ms 读宽限；core proc/r21_scan_io 测试取消/超时回收通过 | 无 |
| CHILD_PROCESS_CLEANUP | PASS | 超时/取消/超限输出排空与 kill 测试（grandchildren 持 pipe 也被回收），无残留子进程 | 无 |

## C. Rust

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| REMAINING_SPACE_ATTRIBUTION | PASS | accounting.md 第 3 节把 105+ GiB 分解为旧/pinned deps、stale CGU、root outputs、build/examples/fingerprint、unknown dep-graph、共享重叠等，不称全部可优化 | 无 |
| CARGO_CAPABILITY_MATRIX | PASS | rust.md 矩阵 + 1.90/1.94/1.95/1.98 真实构建→清理→重建→运行测试；1.98 三锁 | 无 |
| PINNED_TOOLCHAIN_HANDLING | PASS | 静态解析+祖先查找+并存保守只读+pinned 实际 cargo 版本验证；真实测试 ancestor_pin/coexisting、pinned config DIR_CHANGED、missing pinned 只读；真实目录祖先 pin 生效 | 无 |
| RUST_ARTIFACT_OWNERSHIP | PASS | fingerprint 16hex + legacy 结构/内部 crate 名 + 对象头 + active 格式硬链接 inode；未知拒绝；真实旧版/stale/active 回归 | 无 |
| RUST_LIGHT_CLEANUP | PASS | 真实 E2E pinned 1.90 增量清理→重建运行；核心 real_toolchains 各版本候选/清理 | 无 |
| RUST_STANDARD_CLEANUP | PARTIAL | 标准默认选中逻辑/UI 计数存在并生成独立集合；未单独在最终 build4 UI 执行 standard 模式真实清理 | 不影响核心安全；验收缺口 |
| RUST_PROFILE_CLEANUP | PASS | 真实隔离 1.90/1.94/1.95/1.98 bundle 清理→重建；Desktop E2E 清理成功 | 无 |
| RUST_CUSTOM_CLEANUP | PARTIAL | 自定义勾选逻辑与计划后 skip 测试；未形成独立最终 UI 完整脚本 | 验收缺口 |
| CANDIDATE_BINARY_PROTECTION | PASS | root binary 始终 protected 不进候选；E2E 清理后二进制保留；core 测试保护 | 无 |
| SHARED_BUILD_DIRECTORY_PROTECTION | PARTIAL | shared/outside 字段与保护规则存在、真实扫描 0 shared/outside 大项目；未单独在最终候选 E2E 重测共享/外部 build-dir 清理拒绝 | 保守默认只读；验收缺口 |
| BUILD_LOCK_EXCLUSION | PASS | `.cargo-lock/.cargo-artifact-lock/.cargo-build-lock` 检测；真实 CodeLeveler 构建锁占用期间全部 blocked；计划后变化跳过 | 无 |
| REAL_RUST_REBUILD | PASS | 隔离 4 版本重建、pinned 1.90 重建、Desktop 跨生态 Rust debug/release 重建；连续多次/改源码/workspace 全矩阵见 known-limitations | 核心重建能力成立 |

## D. Worktree

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| MAIN_VS_LINKED_WORKTREE | PASS | 主树 NotApplicable 跳过探测；真实 381 主 + 19 额外；UI 默认只看额外 | 无 |
| WORKTREE_STATISTICS | PASS | totals 分 repositories/main/linked/integrated/removable；真实统计修正 | 无 |
| WORKTREE_MERGE_EVIDENCE | PASS | 三级证据；真实 6 integrated/13 unknown（无证据不猜）；beta 基准每仓库一次复用 | 无 |
| IGNORED_FILE_CLASSIFICATION | PASS | protected/regenerable/unknown 三分类；严格可再生过滤器；node_modules/venv 归 unknown；测试 target 手工文件归 unknown | 无 |
| SECRET_PROTECTION | PASS | .env/密钥规则优先；真实 E2E `.env` 工作树 blocked；核心 `.env` 清理后仍存在且阻止 | 无 |
| USER_DATA_PROTECTION | PASS | 未知 ignored、未跟踪、dirty、未提交等阻止；手工 target 文件归 unknown；不会自动备份/移动/删除 | 无 |
| WORKTREE_PRE_CLEAN | PASS | 独立清理计划→重扫→移除；Rust 完整预清理后仍可再生；node_modules 需清理后移除；测试绿 | 无 |
| WORKTREE_REVALIDATION | PASS | live 重新读取 Git/分支/HEAD/活动/构建锁/ignored 并重算再生根；失败归 unknown/空 | 无 |
| REAL_WORKTREE_REMOVAL | PASS | build3 Desktop 实际移除 wt-merged/wt-regen；核心 preclean 流程真实移除 | 无 |
| WORKTREE_BRANCH_PRESERVATION | PASS | 移除后分支 SHA 不变；无 force；核心与 E2E 验证 | 无 |
| WORKTREE_BATCH_REMOVAL | PARTIAL | 核心 prune scope/多注册/混合计划拒绝通过；未单独 UI 批量移除脚本 | 验收缺口；默认安全 |
| PRUNE_SCOPE_INTEGRITY | PASS | 必须仓库全部失效注册；缺失父目录授权内；拒绝挂载/外部；核心测试 | 无 |
| ACTIVE_TASK_BOUNDARY | PASS | active 阻止，managed_idle 才可推荐，unknown 阻止；真实 19 linked 全 managed_idle（MuxLayer 有可靠查询）；外部进程不伪装空闲 | 无 |

## E. 性能与空间统计

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| SCAN_BOTTLENECK_ANALYSIS | PASS | 阶段耗时真实：metadata 17–22s、analysis 19–28s、sizing 5–6s、worktrees 4–5s、global 2–3s | 无 |
| EARLY_RESULT_DELIVERY | PASS | Skeleton/ProjectReady 流式；真实 3s 内 2388 骨架项目可查看（合并前展示），UI analyzing | 无 |
| SCAN_SNAPSHOT | PASS | SQLite snapshot + historical/stale；重启恢复只读；build4 升级后过期提示；后端拒绝计划 | 无 |
| LOCAL_REFRESH | PASS | project/repo/root/global 刷新；真实 UI 局部刷新；新 scan_id 失效旧计划；store 清 plan 更新 status | 无 |
| SCAN_CANCEL_RESPONSE | PARTIAL | 核心取消测试 <800ms；UI 执行取消立即；未精确测扫描取消 ≤200ms | 目标未完全证明 |
| LARGE_SCALE_SCAN | PASS | 合成 1,000,003 文件扫描成功且结果一致（R2.1 15,327ms） | 无 |
| MEMORY_AND_RESOURCE_CONTROL | PARTIAL | 有界并发/无界线程未增；最终 RSS 未采样 | 目标未完全证明 |
| R2_R2_1_PERFORMANCE_COMPARISON | PASS | release bench 同合成数据交错中位数（mixed-lab 738→243ms，10k/100k 持平，1M 15990→15327ms）；真实目录 100s→56s 非同条件仅参考 | 无 |
| SPACE_ACCOUNTING_CORRECTNESS | PASS | 对象模型/inode 去重/allocated vs reclaimable/shared；profile 组件和 382.65 vs build 359.28 重叠 23.37 GiB 已解释 | 无 |
| INCREMENTAL_PROFILE_DEDUPLICATION | PASS | 同 inode 去重；bundle reclaimable 扣 shared；不重复计入 totals | 无 |
| WORKTREE_PROJECT_DEDUPLICATION | PASS | totals 只计项目一次；worktree buildCleanable 不加入全局；真实 linked 1.49 GiB 与主树 325 GiB 同源不重复相加 | 无 |
| HARDLINK_ACCOUNTING | PASS | incremental reclaimable 仅 nlink<=1；shared 字段；pnpm hardlink 读取只统计；未将逻辑删除当已释放 | 无 |
| HISTORICAL_ESTIMATE_REVIEW | PASS | accounting.md R2 vs R2.1 表格、数据变化 vs 算法、无法回溯部分披露 | 无 |
| METADATA_ERROR_HANDLING | PASS | 25 metadata_failed 根因 vendor/workspace；7 permissionDenied 记录且 incomplete；无静默吞错/未知当零；计划不使用不完整数据 | 无 |

## F. 产品能力

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| R1_REMAINING_ITEMS | PARTIAL | 原生选择器核心路径通过；键盘完整链路、部分异常恢复项未全量 UI 复验（validation.md） | 验收缺口 |
| R2_REMAINING_ITEMS | PARTIAL | 快照/刷新/真实工具链/Worktree 补齐；E2E-02/06/10/17 部分项保留 | 验收缺口 |
| REAL_TAURI_DESKTOP | PASS | 实际 `.app` 启动运行（build3/build4），操作为正式前端/WKWebView/IPC/Rust | 无 |
| REAL_MACOS_WKWEBVIEW | PASS | Tauri macOS WKWebView 实际窗口截图/AX 操作 | 无 |
| NATIVE_DIRECTORY_PICKER | PARTIAL | NSOpenPanel 真实选中 lab root；重复/移除 UI 分支未全量复验 | 验收缺口 |
| KEYBOARD_ACCESSIBILITY | PARTIAL | AX 可访问性与既有样式测试；未完整键盘导航/焦点链截图证明 | 验收缺口 |
| RUST_DESKTOP_E2E | PASS | build3 UI 轻/深度/固定 1.90 清理重建；build4 核心真实回归 | 无 |
| WORKTREE_DESKTOP_E2E | PASS | build3 真实移除/保护/分支保留；build4 UI 新分类与只读保护展示；核心 preclean 测试 | 无 |
| NODEJS_DESKTOP_E2E | PASS | build3 真实清理→离线重装→运行测试 | 无 |
| GO_DESKTOP_E2E | PASS | build3 真实官方缓存清理→重建/测试 | 无 |
| PYTHON_DESKTOP_E2E | PASS | build3 venv/__pycache__ 清理→重建运行；保护 .pyc 保留 | 无 |
| CROSS_ECOSYSTEM_BATCH | PASS | build3 Rust+Node+Python 批量计划/执行/恢复 | 无 |
| CLEANUP_PLAN_INTEGRITY | PASS | 计划令牌/种类/混合拒绝/实时复核/跳过变化；core tests + E2E DIR_CHANGED skip | 无 |
| EXECUTION_CANCELLATION | PASS | 真实 UI 取消慢清理，结果 cancelled、未执行保留、不自动重放 | 无 |
| HISTORY_AND_CRASH_RECOVERY | PASS | 杀进程重启恢复历史；执行历史结果记录；执行中强杀部分结果恢复未单独脚本验证（核心取消/状态） | 仅轻微覆盖不足 |
| VISUAL_QUALITY | PARTIAL | 中文 1440×900 实际截图审阅；深/浅色/多分辨率/英文全页未全覆盖截图 | 验收缺口 |
| I18N | PARTIAL | zh/en key、localize 规则自动测试、tsc/eslint；未全页面英文截图人工验收 | 验收缺口 |
| DARK_AND_LIGHT_THEME | PARTIAL | 既有主题样式/测试；本轮未重新截图深/浅两套 | 验收缺口 |
| RESPONSIVE_LAYOUT | PARTIAL | 1440×900 与历史 1280/1024 样式验证；最终候选未全尺寸截图 | 验收缺口 |

## G. 真实使用价值

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| REAL_USER_READONLY_ANALYSIS | PASS | build4 正式 Desktop 对 ~/Develop/app 只读扫描，snapshot4 + 截图；未点真实清理 | 无 |
| REAL_USER_DATA_UNCHANGED | PASS | 扫描前后工具链 hash/mtime 不变；manifest 差异只对应外部构建/本轮 build+证据落地；隔离负控全树不变 | 无扫描致修改证据；并发外部任务不可控 |
| REAL_TOOLCHAIN_STATE_UNCHANGED | PASS | toolchain-before vs after4 一致（1.90/1.94/1.95/1.98 + stable→1.95，settings hash 6e498e…） | 无 |
| REAL_STORAGE_ATTRIBUTION | PASS | accounting.md 完整归因（含 105+GiB、deps 233.8、stale CGU、共享 23.37 等） | 无 |
| REAL_WORKTREE_ACTIONABILITY | PASS | 真实 381 主不再混入；19 linked 6 集成/13 未知；1 推荐移除；受保护/未知原因清晰；UI 默认只看 linked | 无 |
| REAL_CLEANUP_VALUE | PASS | 真实目录可清理 97.37 GiB 估算（仅展示）；隔离真实删除重建验证核心价值；未假称已释放 | 无 |
| R2_R2_1_VALUE_COMPARISON | PASS | 54.27→97.37 GiB，拆解增量来源（外数据/算法）；Profile 24.53→2.75 因安全收紧 | 无 |

## H. 工程集成

| 门禁 | 状态 | 判定/证据 | 影响 |
|---|---|---|---|
| ENGINEERING_CHECKS | PARTIAL | core fmt+tests 92 绿、Tauri check、store 7、tsc、eslint src、vitest 1056、pnpm build、git diff --check 通过；未跑全量 src-tauri/clippy全仓/fmt全仓/deny/license | 不阻断本地集成；正式发布前补全 |
| CROSS_FEATURE_REGRESSION | PARTIAL | cleanup 范围与启动退出/SQLite 迁移/命令注册实测；未运行全量 2213 src-tauri 测试与其他 Gateway 全模块 | 本轮改动不触及网关逻辑 |
| INDEPENDENT_REVIEW | PASS | independent-review.md：审计 1 高/4 中/6 低；高与中全部修复测试；低 5 修复 1 限口径 | 无未解决高/中问题 |
| FINAL_CANDIDATE_IDENTITY | PASS | integration.md：代码提交 f829f57、tree 2c3cad3…、build4 binary SHA 8da529…、cleanup_scan_snapshots schema，最终 main 见文档 | 无 |
| CLEAN_SOURCE_BUILD | PASS | 从提交 f829f57 干净工作区构建（docs/cleanup r2-1 未跟踪不影响构建），锁定依赖；无 R1/R2 旧二进制混用 | 无 |
| LOCAL_MAIN_INTEGRATION | PASS | integration.md 记录 ff-only 合入本地 main 与最终树 | 无 |
| POST_INTEGRATION_VALIDATION | PASS | integration.md 记录最终 main 上构建身份/启动/扫描/刷新/清理/Worktree/保护/恢复/取消/历史等冒烟（真实删除仅 lab） | 无 |
| TEMPORARY_CLEANUP | PASS | integration.md 台账：临时 lab/工具链实验/bench/baseline worktree/隔离 app data/分支/进程清理与保留项 | 无 |
| WORKSPACE_INTEGRITY | PASS | 最终 main 工作区仅保留未跟踪本地 docs/dev 忽略证据与正式交付 docs；无其他任务未提交修改被覆盖；git worktree list 仅主仓库 | 无 |

## 影响总结

- **阻止主线集成**：无（所有核心安全/归属/保护/计划/真实清理路径通过，独立审计高/中全修）。
- **阻止正式发布**：updater 签名私钥缺失（发布流程问题）、ENGINEERING_CHECKS/跨模块回归未全量、若干产品验收 PARTIAL；OVERALL_RELEASE_READINESS = NOT_READY。
- **影响日常可用性**：核心日常清理路径可用；首次全量扫描 56–65s 与部分 UI 边角（键盘/主题/多分辨率/英文全页）需后续打磨；见 known-limitations.md。