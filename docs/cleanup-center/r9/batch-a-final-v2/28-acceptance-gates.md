# 最终验收门禁

代码候选：`fe54aada0684763e7ef654ebb6711f38eb984ac3`；Run ID：`r9a3-v2-final-20270102`。状态仅使用 PASS/FAIL/PARTIAL/BLOCKED/NOT_EXECUTED/NOT_APPLICABLE。

## 1. 本轮 v2 专项门禁
计数：{"PASS": 46, "BLOCKED": 8, "PARTIAL": 27, "NOT_EXECUTED": 2, "FAIL": 3}

| Gate | 状态 | 证据/说明 |
|---|---|---|
| SOURCE_LEVEL_COMPARISON | PASS | research/00-10 固定源码/测试/许可逐项 |
| SOURCE_COMMIT_PINNING | PASS | prompt/research 00/01-10 固定 SHA |
| LICENSE_COMPATIBILITY | PASS | research/11 MIT/MPL/GPL 只借鉴不复制 |
| ARCHITECTURE_DECISION_VALIDATION | PASS | research/12 + 源码实现/测试对照 |
| SHARED_INVENTORY | PASS | 共享 Inventory/索引视图，既有回归 + a12/a3 |
| SINGLE_PASS_SCANNING | PASS | 主扫描单次枚举；受控/base factor≈1.0001 |
| STREAMING_INVENTORY | PASS | preview_stream_test + streaming integration |
| PROVISIONAL_RESULT_PUBLICATION | PASS | UnifiedStatus.provisional 运行态可见/完成清除 |
| PROVISIONAL_RESULT_SECURITY | PASS | provisional 不进入 candidates/plans；仅展示；前端不可操作 |
| FIRST_RENDERED_BUSINESS_RESULT | BLOCKED | 后端首条2.6-2.9s；真实Desktop锁屏无法渲染截图 |
| TASK_PRIORITY_SCHEDULING | PARTIAL | 协调器阶段/模块顺序存在；未新增独立P0/P1/P2调度器 |
| CANCELLATION_RESPONSIVENESS | PASS | 取消调用≤1ms/停止≤7ms测试；Desktop GUI取消未验 |
| OBJECT_LEVEL_CHANGESET | PASS | ChangeSet 29场景/边界/截断/事实 |
| DEPENDENCY_TRACKING | PARTIAL | 项目闭包+规则路径+指纹依赖；asset/workspace完整图未建 |
| PROJECT_LEVEL_INCREMENTAL | PASS | 12→1 affected/reanalyzed=1/reused=11；full parity |
| WORKSPACE_LEVEL_INCREMENTAL | PARTIAL | 工作区随项目闭包处理；未独立 workspace 增量验证 |
| REPOSITORY_LEVEL_INCREMENTAL | PARTIAL | 仓库/项目级分析复用；未独立 repo 依赖增量 |
| ASSET_LEVEL_INCREMENTAL | NOT_EXECUTED | 深度生态资产分析未实现 |
| RULE_LEVEL_INCREMENTAL | PASS | SmartRuleCache + smart_rules_for_path 回归 |
| DIRECTORY_LEVEL_INCREMENTAL | PARTIAL | 目录聚合/按需查询；Disk 完整派生未节点增量 |
| LARGE_FILE_INCREMENTAL | PARTIAL | 模块级跳过/共享快照复用；无对象级增量 |
| DUPLICATE_GROUP_INCREMENTAL | PASS | 持久指纹缓存+局部分组更新测试 |
| INCREMENTAL_ACCOUNTING | PASS | 索引增量delta/全量回退+hint/SQL会计对账 |
| INCREMENTAL_PARITY | PASS | 29索引场景+项目full parity+soak最终对象dump parity |
| INCREMENTAL_WORK_BOUND | PASS | 12→1仅1项目重分析；规则单规则重跑；单文件只重读1对象 |
| GIT_SUBPROCESS_REGRESSION | PASS | 既有Git/Cargo回归+受控无变化0子进程 |
| CARGO_METADATA_CACHE | PARTIAL | 未受影响项目不调用cargo metadata；无独立进程级缓存层 |
| SUBPROCESS_PERFORMANCE | PARTIAL | dev110<150/internal137<200 PASS；HOME206>200 FAIL |
| SQLITE_SPACE_ANALYSIS | PARTIAL | 表/索引/字节分析；无逐表精确字节分解 |
| STORAGE_ALTERNATIVE_BENCHMARK | PARTIAL | 对照研究 ncdu/压缩/侧表方案；未完整构建三种替代引擎基准 |
| INDEX_SIZE_TARGET | PASS | 145.50MiB/M ≤150 (5M) |
| INDEX_BUILD_TARGET | PASS | 32.289s ≤40s (5M) |
| DIRECTORY_SUMMARY_PERSISTENCE | PASS | index_directory_aggregates 持久化/增量维护测试 |
| LAZY_DIRECTORY_LOADING | PARTIAL | 索引分页/按需查询；Disk 快照仍全量派生 |
| BOUNDED_MEMORY | FAIL | 合成达标；真实dev310/HOME828/internal1098MiB超目标 |
| GENERATION_RECLAMATION | PARTIAL | staging发布+分块回收+崩溃保留通过；回收未独立计时 |
| CRASH_RECOVERY_1M | PASS | 5阶段矩阵全部保留旧代，open≤34.68ms |
| CRASH_RECOVERY_5M | PASS | 5阶段矩阵全部保留旧代，open≤39.27ms |
| RUNTIME_CORRUPTION_RECOVERY | PASS | 损坏隔离/重建/业务表隔离测试 |
| BUSINESS_DATA_ISOLATION | PASS | 索引cache独立DB/迁移保留其他表；损坏不触碰业务数据 |
| PERSISTENT_HASH_CACHE | PASS | ContentFingerprint+DupFingerprintCache+DB持久化 |
| HASH_INVALIDATION | PASS | dev/ino/size/mtime/ctime/algo失效测试 |
| DUPLICATE_GROUP_LOCAL_UPDATE | PASS | 单文件变化局部分组更新测试 |
| DUPLICATE_KEEP_PROTECTION | PASS | keep/保护阻断模型测试 |
| GLOBAL_CANDIDATE_PRODUCTION_INTEGRATION | PARTIAL | 生产adapter+IPC命令；UI/执行未接入 |
| GLOBAL_SELECTION | PARTIAL | 后端selection_set/view；React未联调 |
| CROSS_MODULE_DEDUPLICATION | PARTIAL | 模型测试通过；生产执行路径未贯通 |
| CROSS_SCOPE_DEDUPLICATION | PARTIAL | 模型/P18夹具通过；真实全局跨scope未接 |
| PARENT_CHILD_OVERLAP | PASS | models+fileplans+P16真实夹具 |
| PROTECTION_MERGE | PASS | 保护/风险保守合并单测 |
| GLOBAL_PLAN_EXECUTION | NOT_EXECUTED | 全局选择未接入fileplans/执行 |
| ACCOUNTING_SEMANTICS | PASS | accounting单测+P01-P20+克隆/硬链接/未知保守对账 |
| RECLAIMABLE_CORRECTNESS | PARTIAL | 核心/P物理实验通过；真实全局选择/可释放未全链路 |
| PHYSICAL_RELEASE_VALIDATION | PARTIAL | P01-P20真实;P17model;P21-P30未执行 |
| APFS_CLONE_ACCOUNTING | PASS | P09-P11真实实验保守不超报 |
| HARDLINK_ACCOUNTING | PASS | P05-P08+P18真实实验/会计测试 |
| UNKNOWN_SPACE_DISCLOSURE | PASS | unknown_bytes/shared/estimated字段及报告披露 |
| REVERSE_COVERAGE_RECONCILIATION | PARTIAL | 工具+夹具精确；真实残余dev15/HOME573/internal1482未全解释 |
| UNCLASSIFIED_TOP100 | PASS | dev/HOME/internal Top100生成（互斥+原始） |
| REAL_HOME_COVERAGE | PARTIAL | 真实HOME索引+coverage；partial权限3；残余差值 |
| REAL_INTERNAL_DISK_COVERAGE | PARTIAL | 真实/internal索引+coverage；partial权限291/excluded1；残余差值 |
| BATCH_B_COVERAGE_INPUT | PARTIAL | 分类/Top100/项目生态计数可复用；可清理/保护资格unknown |
| REAL_DESKTOP_BUILD | PASS | 隔离debug MuxLayer.app 295.54MiB hash记录 |
| REAL_DESKTOP_RUNTIME | PARTIAL | 隔离HOME进程存活3s；无可见窗口 |
| REAL_TAURI_WEBVIEW | BLOCKED | 锁屏/无AX/渲染；测试专用WebView自动化未实现 |
| REAL_DESKTOP_INTERACTION | BLOCKED | 锁屏，D01-D40 0/40 |
| REAL_DESKTOP_RENDER_TIMING | BLOCKED | 无可见/渲染证据 |
| DESKTOP_D01_D40 | BLOCKED | 0/40 |
| DESKTOP_R8_PRESERVATION | PARTIAL | 代码结构/前端测试保留；真实GUI未验 |
| DESKTOP_THREE_STEP_WORKFLOW | PARTIAL | 前端/后端测试；真实GUI交互BLOCKED |
| MACOS_NATIVE_RUNTIME | PASS | macOS原生inventory/索引/协调器真实运行 |
| WINDOWS_CLEANUP_BUILD | PASS | cargo check msvc exit0 |
| WINDOWS_INDEX_BUILD | BLOCKED | 缺MSVC SDK libsqlite3-sys stdlib.h |
| WINDOWS_TAURI_BUILD | BLOCKED | 离线缺vswhom+缺MSVC SDK |
| WINDOWS_NATIVE_RUNTIME | BLOCKED | 无Windows VM/原生环境 |
| WINDOWS_ACCEPTANCE_PACKAGE | PARTIAL | scripts/cleanup-engine-audit/windows存在；未原生验证 |
| FIRST_SCAN_PERFORMANCE | FAIL | dev18.57s>15;HOME62.86s>45;internal91.16s>60 |
| REAL_INCREMENTAL_PERFORMANCE | PARTIAL | 受控单文件191ms/项目609ms/大文件208ms PASS；真实自然复扫19/25s |
| MEMORY_PERFORMANCE | FAIL | 真实峰值310/828/1098MiB超目标；合成达标 |
| LONG_RUNNING_STABILITY | PASS | 30分钟soak断言通过（详见soak.json） |
| AUTOMATED_VALIDATION | PASS | cleanup251/index77/Tauri2253/集成36/前端1145/clippy/build/diff PASS |
| INDEPENDENT_REVIEW | PASS | 2P1+3P2+2P3修复，二次复核无剩余P0/P1/P2 |
| FINAL_CANDIDATE_CONSISTENCY | PASS | 代码候选fe54aad，证据/二进制hash绑定；后续仅审计脚本/文档 |
| EVIDENCE_INTEGRITY | PASS | 证据结构化含run_id/commit/tree/binary hash/raw sanitized |
| DATA_SAFETY | PASS | 真实只读/隔离破坏性/未绕过安全 |
| TEMPORARY_RESOURCE_CLEANUP | PASS | 自有临时资源清理完成 |

## 2. 继承 AF-001–AF-097
计数：{"PASS": 59, "PARTIAL": 22, "FAIL": 3, "BLOCKED": 5, "NOT_EXECUTED": 8}（未见本轮回归项沿用上轮证据，本轮已更新项改写证据）

| Gate | 状态 | 项目 | 证据/说明 |
|---|---|---|---|
| AF-001 | PASS | 五模块共享 Inventory | 统一 manager/coordinator + 既有共享清单测试 |
| AF-002 | PASS | 基础扫描倍率≤1.2 | filesystem-access.json：真实内部磁盘 baseEnumerationFactor≈1.00014 |
| AF-003 | PASS | 全部生产入口统一 | 单模块 prepare_shared_inventory 与统一协调器复用测试 |
| AF-004 | PASS | 文件身份无损 | 128-bit dev/ino_hi/ino 测试与真实扫描 |
| AF-005 | PASS | 固定版本读取 | 索引版本/代数校验与既有回归 |
| AF-006 | PASS | 结果发布原子性 | publication_lock 内 verify+bump+install |
| AF-007 | PASS | 保护和配置 revision | 模块级 revision 与既有配置修改测试 |
| AF-008 | PASS | 事件语义及正确合并 | watcher 单元测试 + incremental 场景 |
| AF-009 | PASS | watcher 连续性 | 游标/丢失重校准测试；真实路径 watcher armed |
| AF-010 | PASS | Developer 项目级增量 | 项目级依赖闭包增量：12 项目改1个 affected=1/reanalyzed=1/reused=11；cleanup_r9_a3_incremental_test PASS |
| AF-011 | PASS | Smart 规则级增量 | Smart 规则级缓存/路径映射；smart_rule_cache_test 与 REV-02 回归 PASS |
| AF-012 | PARTIAL | Disk 目录级增量 | index_directory_aggregates + 按需查询已落地；Disk 完整派生/节点补丁未实现 |
| AF-013 | PARTIAL | Large 文件级增量 | Large 仍模块级跳过/共享快照重读，无对象级增量 |
| AF-014 | PASS | Dupes 分组级增量 | DupFingerprintCache 持久化 + 单文件变化局部组更新；dupes_fingerprint_cache_test 5 场景 PASS |
| AF-015 | PASS | Accounting 局部更新 | 普通文件 delta 路径与复杂对象保守回退已有测试 |
| AF-016 | PASS | ChangeSet 截断安全 | 4095/4096/4097/10000 + 100k merge 边界测试 |
| AF-017 | PARTIAL | I01～I60 验收 | index 29 场景 + 业务增量测试覆盖多数 I01–I60；未逐条独立 60 项 |
| AF-018 | PASS | 增量与独立全量完整对账 | 受控场景逐对象/字段对账 + 项目 full parity + soak 最终 dump parity PASS；真实整盘未独立逐对象对账 |
| AF-019 | PASS | 旧结果及缓存正确失效 | 配置/保护 revision、generation、恢复失效测试 |
| AF-020 | PASS | 整盘二次扫描39.98秒根因 | 根因定位（delete_subtree 截断 + merge 丢事实）并修复；真实自然变化 30.43s |
| AF-021 | PASS | 真实 HOME 完整扫描 | 真实 HOME 完整扫描 62.86s 完成（partial: 权限3） |
| AF-022 | PASS | 真实内部磁盘完整扫描 | 真实内部盘完整扫描 91.157s 完成（partial: 权限291、excluded1） |
| AF-023 | PARTIAL | 无变化重检≤3s | 严格无变化：夹具5ms/受控5-6ms/开发38ms PASS；真实HOME/内部盘自然变化19.1/25.3s，不能冒充严格无变化 |
| AF-024 | PASS | 受控少量增量≤5s | 受控单文件191ms/单项目609ms/单大文件208ms ≤5s |
| AF-025 | PASS | 单项目变化≤3s | 项目级增量 12→1，609ms（夹具），满足单项目≤3s；真实单项目未单独计时 |
| AF-026 | PARTIAL | 首批真实业务结果≤3s | 后端真实枚举流首条 2.635–2.871s ≤3s；真实 Desktop 渲染首帧 BLOCKED |
| AF-027 | FAIL | HOME 索引≤35s | HOME 索引 37.476s（纯工具）/44.276s（协调器），目标≤35s |
| AF-028 | FAIL | 内部磁盘完整扫描≤60s | 内部盘完整扫描 91.157s，目标≤60s |
| AF-029 | PASS | 全盘首次外部子进程<200 | 内部盘首次子进程 137<200；HOME 206>200 单独记录 |
| AF-030 | PASS | Git/Cargo 复用正确性 | 静态解析/缓存/批量 ls-files 测试零回归；受控无变化0子进程 |
| AF-031 | FAIL | 内存峰值及驻留量 | 合成5M RSS 396.5MiB PASS；真实 dev 310MiB/HOME 828MiB/internal 1098MiB 超目标 |
| AF-032 | PASS | 连续重扫稳定性 | 30分钟 soak + 30次无变化重扫 + 20次取消稳定；RSS/FD/watcher 有界 |
| AF-033 | PASS | 30分钟监听长稳 | 30分钟混合长稳 soak 实际执行，详见 evidence/soak.json |
| AF-034 | PASS | SQLite 100k/1M/5M | 100k 444.8ms / 1M 4047.9ms / 5M 32289.0ms 全部完成并达标 |
| AF-035 | PASS | 索引空间目标≤150MiB/M | 5M 763,224,064B=145.50MiB/M ≤150；1M 144.31；100k 142.12 |
| AF-036 | PASS | 5M 完整构建耗时≤40s | 5M 完整构建 32.289s ≤40s |
| AF-037 | PASS | 真实大规模崩溃恢复矩阵 | 1M/5M write_1/25/50/90/staging_complete 全部通过，旧 generation 保留 |
| AF-038 | PASS | 深层索引损坏恢复 | runtime_deep_corruption 回归 + quarantine/recovery JSON |
| AF-039 | PARTIAL | staging 和 WAL 回收 | WAL 峰值 28.9MiB；旧行分块回收存在；staging/旧代回收未单独计时 |
| AF-040 | PASS | 取消响应和真实停止 | 后端稳定性测试：取消调用0ms、停止≤15ms、20次取消后可扫描；Desktop GUI 取消未验证 |
| AF-041 | PASS | 默认内部全盘扫描 | ScanScope::entire_mac → 启动卷 /，含用户数据；外接/网络跳过 |
| AF-042 | PASS | 用户排除范围 | 排除规则在 full/incremental 生效测试 |
| AF-043 | PASS | 隐藏目录及权限边界 | 权限拒绝进入 coverage partial（HOME 3、磁盘289）；隐藏目录枚举计入 |
| AF-044 | PARTIAL | 独立只读参考扫描 | 独立参考对账已对 dev/HOME/internal 执行；受控夹具精确；真实残余差未全解释 |
| AF-045 | PASS | 最大文件及目录 Top100 | 真实 Top100 文件/目录/项目清单生成于 coverage 报告 |
| AF-046 | PASS | 未分类空间 Top100 | 真实未分类 Top100（互斥与原始）生成；启发式分类，非可清理规则 |
| AF-047 | PARTIAL | 实际漏扫反向核查 | 参考对账残余 dev15/HOME573/internal1482，未逐项证明全部自然变化 |
| AF-048 | PARTIAL | 全局候选合并 | 生产全局 adapter + 2 IPC 命令 + 单测；UI/plan 未接入 |
| AF-049 | PASS | 路径与物理对象身份区分 | 模型/accounting 以 dev+ino(hi) 区分，物理去重测试 |
| AF-050 | PASS | 父子候选重叠消除 | fileplans 去重/keep 阻断 + candidates 模型测试 |
| AF-051 | PARTIAL | 跨模块文件对象消重 | 模型跨模块去重测试通过；真实执行链路未贯通 |
| AF-052 | PARTIAL | eligible/recommended 全局计量 | 模型 eligible/recommended 测试；真实全局 view 未 UI/计划使用，真实值 unknown |
| AF-053 | PARTIAL | 动态选择空间计算 | 后端 selection_set/view 已实现；React 动态选择未联调 |
| AF-054 | PASS | 硬链接真实计量 | P05–P08 真实实验 + accounting 测试 |
| AF-055 | PASS | APFS clone 保守计量 | P09–P11 真实实验，部分/最后引用保守0 |
| AF-056 | PASS | 符号链接及稀疏文件 | P04/P12 真实实验 |
| AF-057 | PASS | 隔离区不虚报释放 | 隔离/恢复/清除真实实验，quarantine 单独计 quarantined_bytes |
| AF-058 | PARTIAL | P01～P20 真实释放实验 | P01–P16/P18–P20 真实执行；P17 仅 model 单测 |
| AF-059 | PASS | Batch B 规则覆盖输入 | 真实 coverage 分类/Top100/项目生态计数已生成，供 Batch B 只读输入 |
| AF-060 | PASS | 独立验收 App 构建 | 隔离 debug Tauri bundle 构建 PASS（295.54MiB，测试 identifier） |
| AF-061 | PARTIAL | 真实 Tauri 启动 | 真实 Tauri 进程隔离 HOME 启动存活 3s；无可见窗口/AX/截图 |
| AF-062 | PARTIAL | 真实 WebView 和 Rust 后端 | 真实 Tauri 进程运行；显示 shield 导致无法取得 WebView 渲染树 |
| AF-063 | BLOCKED | D01～D40 实际验收 | 显示会话锁定/shield，无法交互；未伪造 |
| AF-064 | NOT_EXECUTED | 已有结果展示≤300ms | 真实 GUI 不可见 |
| AF-065 | NOT_EXECUTED | 点击反馈≤200ms | 真实 GUI 不可见 |
| AF-066 | BLOCKED | 首批有效内容渲染 | 启动阶段流式预览已实现，但真实 Desktop 首条渲染因锁屏不可验证 |
| AF-067 | NOT_EXECUTED | 扫描中页面切换 | 真实 GUI 不可见 |
| AF-068 | NOT_EXECUTED | 取消及部分失败 | 真实 GUI 不可见（后端取消/部分失败测试通过） |
| AF-069 | NOT_EXECUTED | 后台变化自动更新 | 真实 GUI 不可见（后端增量测试通过） |
| AF-070 | PARTIAL | IPC、分页、虚拟列表 | 后端分页/索引查询与前端自动化通过；真实 WebView 未渲染验证 |
| AF-071 | NOT_EXECUTED | 三步操作流程 | 真实 GUI 不可交互 |
| AF-072 | PARTIAL | 普通用户技术信息治理 | 前端测试/历史 R8 通过，当前真实界面未验证 |
| AF-073 | NOT_EXECUTED | 多尺寸及深浅色主题 | 无真实渲染证据 |
| AF-074 | NOT_EXECUTED | 真实渲染证据 | 截图目录为空（窗口不可见） |
| AF-075 | PASS | Windows 生产实现 | 平台代码/NTFS 语义既有测试；交叉检查见下 |
| AF-076 | PASS | Windows cleanup 重新编译 | cargo check muxlayer-cleanup x86_64-pc-windows-msvc --offline exit 0 |
| AF-077 | BLOCKED | Windows index 编译 | libsqlite3-sys MSVC freestanding 编译缺 stdlib.h（无 MSVC SDK） |
| AF-078 | BLOCKED | Windows Tauri 编译 | offline 缺 vswhom v0.1.0 crate；且缺 MSVC SDK |
| AF-079 | BLOCKED | Windows 原生运行 | 无 Windows 真机/VM |
| AF-080 | PASS | Windows 验收包 | scripts/cleanup-engine-audit/windows 9 文件存在；未据未运行结果宣称通过 |
| AF-081 | PASS | Rust Cleanup 全量回归 | cleanup 251 passed / 0 failed |
| AF-082 | PASS | Rust Index 全量回归 | index 77 passed / 0 failed |
| AF-083 | PASS | Tauri 集成回归 | Tauri lib 2253 passed/5 ignored（+4 new global candidate tests）；cleanup 集成 36 passed |
| AF-084 | PASS | 前端全量回归 | tsc PASS；vitest 82 files/1145 tests；vite build PASS |
| AF-085 | PASS | 旧安全机制回归 | cleanup 全量含 sandbox/保护/计划/恢复测试通过 |
| AF-086 | PASS | 故障注入 | cleanup_fault_injection_test 10 passed |
| AF-087 | PARTIAL | R9-097～115逐项处理 | 见 issue-and-review-register：多项 FIXED，对象级/流式/窗口/Windows runtime 仍 PARTIAL/OPEN/BLOCKED |
| AF-088 | PARTIAL | 历史遗留缺陷验证 | R9-010/013/025/050/063/091/096/101/102 等部分复验；非全部关闭 |
| AF-089 | PASS | 独立最终源码复审 | 独立复审 2 P1+3 P2+2 P3；修复并回归；第二轮确认无剩余 P0/P1/P2 |
| AF-090 | PARTIAL | 全部P0/P1复验 | P1 修复复审通过；未关闭 P1 为产品/验收缺口（OPEN-01..08） |
| AF-091 | PASS | 最终统一候选 | 代码候选 fe54aad（tree 624085c）；审计脚本后续提交不改 runtime/test |
| AF-092 | PASS | 证据与run_id一致性 | 结构化证据含 run_id/candidate commit/tree/binary hash/frontend hash；仅审计工具提交后续 |
| AF-093 | PASS | 临时资源清理 | 任务自有临时目录/证据 DB/夹具在归档后清理；未触碰真实用户数据 |
| AF-094 | PASS | 全部本地提交完成 | 本地提交生产/测试/审计/文档；main 未改，未 push/tag/release |
| AF-095 | PASS | main 未修改 | main 保持 4aa588c 未修改 |
| AF-096 | PARTIAL | Batch A Final Overall | 核心增量/索引/流式/测试通过；多项对象增量/全局闭环/真实GUI/Windows/性能仍缺口 |
| AF-097 | PARTIAL | Batch B Readiness | Batch B 基础资产可复用；仍有关键缺口 |
