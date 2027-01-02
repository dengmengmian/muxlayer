# MuxLayer Cleanup Engine R9 — Batch A Final Closure 最终报告

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- 起始 HEAD：`7675cd9`（tree `c1d5fa2`）
- 生产候选：`053f2994ac509da8a749d0a8afb25dccf243ff55`（tree `e4151e723019625940808c695d46aba78cb5873c`）；真实基准在 `7d396ba698a4ceb9af17fbb7bc66a89dac716fde` 执行，最终候选仅追加复审修复（不做基准路径优化）
- 本地 main（未修改）：`1e781e3e684980b2115697852071a1e800f34b7b`
- 日期：2027-01-02
- 总体判定：**PARTIAL**。根因修复、增量作用域、恢复、候选模型、P01–P20、1M/5M 索引与部分崩溃矩阵、自动化回归均取得真实证据；但**对象级业务增量、首批流式业务结果、真实 Top100/反向对账、全局候选生产接入、真实 Desktop D01–D40、Windows 原生运行、30 分钟长稳**仍未完成，不得宣称 Batch A 全部通过。

## 1. 最终状态

```text
BATCH_A_IMPLEMENTATION_COMPLETE = PARTIAL
BATCH_A_VALIDATION_COMPLETE = PARTIAL

SHARED_INVENTORY = PASS
SINGLE_PASS_SCANNING = PASS
INVENTORY_VERSION_CONSISTENCY = PASS
PUBLICATION_CONSISTENCY = PASS
CONFIGURATION_REVISION = PASS
PROTECTION_REVISION = PASS

PRECISE_INCREMENTAL_INDEX = PASS
PROJECT_LEVEL_INCREMENTAL = PARTIAL
RULE_LEVEL_INCREMENTAL = PARTIAL
DIRECTORY_LEVEL_INCREMENTAL = PARTIAL
LARGE_FILE_INCREMENTAL = PARTIAL
DUPLICATE_GROUP_INCREMENTAL = PARTIAL
INCREMENTAL_ACCOUNTING = PASS
INCREMENTAL_PARITY = PASS

FIRST_SCAN_PERFORMANCE = FAIL
FIRST_VALID_RESULT_LATENCY = FAIL
REAL_INCREMENTAL_PERFORMANCE = PARTIAL
SUBPROCESS_PERFORMANCE = PARTIAL
MEMORY_PERFORMANCE = PARTIAL
LONG_RUNNING_STABILITY = PARTIAL

INDEX_STORAGE_SIZE = FAIL
INDEX_BUILD_PERFORMANCE = FAIL
INDEX_CRASH_RECOVERY = PARTIAL
INDEX_CORRUPTION_RECOVERY = PASS

FULL_DISK_COVERAGE = PARTIAL
REVERSE_COVERAGE_RECONCILIATION = PARTIAL
UNCLASSIFIED_SPACE_ANALYSIS = NOT_EXECUTED
GLOBAL_CANDIDATE_MERGE = PARTIAL
CROSS_MODULE_DEDUPLICATION = PARTIAL
ACCOUNTING_CORRECTNESS = PARTIAL
PHYSICAL_RELEASE_VALIDATION = PARTIAL

REAL_DESKTOP_BUILD = PASS
REAL_DESKTOP_RUNTIME = PARTIAL
REAL_DESKTOP_INTERACTION = BLOCKED
DESKTOP_R8_ARCHITECTURE = PARTIAL
DESKTOP_THREE_STEP_WORKFLOW = PARTIAL

MACOS_NATIVE_RUNTIME = PASS
WINDOWS_IMPLEMENTATION = PASS
WINDOWS_COMPILE = PARTIAL
WINDOWS_NATIVE_RUNTIME = BLOCKED

AUTOMATED_VALIDATION = PASS
INDEPENDENT_REVIEW = PASS
EVIDENCE_INTEGRITY = PASS
DATA_SAFETY = PASS
TEMPORARY_RESOURCE_CLEANUP = PASS

OPEN_P0 = 0
OPEN_P1 = 20
OPEN_P2 = 1
OPEN_P3 = 0

BATCH_A_FINAL_OVERALL = PARTIAL
READY_FOR_BATCH_B = PARTIAL

LOCAL_MAIN_INTEGRATION = NOT_REQUESTED
PUSH = NOT_EXECUTED
TAG = NOT_EXECUTED
RELEASE = NOT_EXECUTED
```

> 注：`OPEN_P1=20` 按 `issue-and-review-register.md` 中状态非 FIXED/PASS 的 P1 行精确计数（对象级增量、流式首批、Top100/反向覆盖、全局候选接入、Desktop GUI、Windows 运行、长稳等）；独立复审发现的 2 P1 + 6 P2 已修复并回归，无新增未关闭 P0。

## 2. 真实基准对照（同一候选 release）

环境：macOS arm64 Darwin 25.6.0，8 逻辑核，16 GiB，APFS；真实用户目录只读。
所有本轮结果均带 `run_id`，数据见 `evidence/benchmark-summary.json` 与 `run-manifest.json`。

| 指标 | A.1.1 Final | A.1.2 | 本轮 Final Closure | 目标 | 状态 |
|---|---:|---:|---:|---:|---|
| 开发目录完整扫描 | 23.09s | 18.92s | 21.35s（索引 8.89s，216 子进程） | ≤15s | FAIL |
| HOME 完整扫描 | 88.68s | 64.50s | 58.49s（索引 39.81s，136 子进程） | 实测/索引≤35s | PARTIAL（索引 FAIL） |
| 内部磁盘完整扫描 | 106.06s | 100.02s | 95.67s（索引 68.04s，137 子进程） | ≤60s | FAIL |
| HOME 二次扫描 | 145.32s | 5.33s | 16.42s（自然变化；受控无变化 5ms） | 实测 | PARTIAL |
| 内部磁盘二次扫描 | 41.57s | 39.98s | 30.43s（自然变化；根因已修） | 实测并解释 | PARTIAL |
| 严格无变化重检 | 部分通过 | 部分通过 | 受控 5–30ms / 100k 5ms / 0 子进程 | ≤3s | PASS（夹具） |
| 受控少量变化 | 未完整验证 | 未完整验证 | 单文件 186ms / 单项目 637ms / 单大文件 197ms | ≤5s | PASS（夹具） |
| 整盘首批真实结果 | 84.87s | 77.00s | 75.82s（HOME 45.16s） | ≤3s | FAIL |
| 真实 GUI 首帧 | 未测 | 未测 | 未取得可见窗口（显示 shield） | ≤200ms 反馈 | BLOCKED |
| HOME 子进程 | 643 | 136 | 136 | <200 | PASS |
| 整盘子进程 | 644 | 207 | 137 | <200 | PASS |
| 整盘增量子进程 | 643 | 135 | 134–135（自然变化仍重跑 Dev） | 按负载实测 | PARTIAL |
| 整盘峰值内存 | 约1.2GiB | 约1.36GiB | 1.16GiB 首次 / 1.32GiB 二次（RSS） | 实测/受控 | PARTIAL |
| 5M 索引大小 | — | 1.54GB | 1,538,428,928B（≈293MiB/M） | ≤150MiB/M | FAIL |
| 5M 索引构建 | 76.43s | 待核实 | 70.35s（write 40.60 + finish 29.75） | ≤40s | FAIL |
| 5M 真实中断恢复 | 未充分验证 | 未完整验证 | 1M/5M 5 个写入/staging 阶段通过；旧结果首摘要 ≤0.03ms | ≤5s（全矩阵） | PARTIAL |

补充：受控夹具首次 3.41s/首批 2.62s；100k 文件首次 4.14s/首批 3.59s/索引 0.64s/无变化 5ms；
真实开发目录无变化 30ms/0 子进程。真实 HOME/内部磁盘存在自然文件系统变化，因此不将受控
无变化数字冒充真实整盘严格无变化结果。

## 3. 必答问题（34 项）

1. **39.98s 根因**：`delete_subtree` 无条件设置 `ChangeSet.truncated=true`；同时 pending merge 丢失子树失效事实。直接导致所有模块标记 `changeset_truncated` 并全量重算（索引仅 4.58s，Dev 21.5s、Disk 4.6s、Dupes 5.0s 与总耗时吻合）。已修复为按子树事实/模块作用域判断；本轮真实自然变化二次 30.43s，但受控严格的无关删除用例 Large/Dupes/Smart/Dev 正确跳过。
2. **单普通文件变化更新多少**：受控实测 1 个变更目录、1 条 ChangeSet added、Disk 重新从索引派生（0ms 级）、仅受影响模块重跑（本夹具由于 temp 根在 Smart 根内额外触发 Smart）；无关 Dev/Dupes/Large 跳过。SQL 行数未单独导出到该场景；非对象级局部更新。
3. **单 Rust 项目变化重算多少项目**：模块级重算，当前会重新分析该 scope 内所有项目（真实开发目录 616 个、HOME/整盘 1306 个）；没有做到只更新 1 个项目。夹具单项目场景 637ms/11 子进程仅证明模块选择性失效，不是项目级对象更新。
4. **单缓存文件变化执行多少条 Smart 规则**：Smart 未受影响时 0；一旦落在 Smart 根内会整模块重算全部既有 Smart 规则（代码中 13 条规则定义），未实现规则级局部重算。
5. **单重复文件变化重读多少其他文件**：Dupes 受影响时整模块基于共享快照对候选大小碰撞集重新哈希/分组（整盘运行实际 `contentHashes=105`、`bytesHashed=1.895GB`）；没有按单个重复组的持久化哈希缓存，无法保证只重读该组。
6. **Disk 是否仍重建完整目录树**：是。`derive_inventory_views` 每次从已发布索引派生完整 Disk 树（真实整盘 3.98–4.17s、HOME 2.56–2.88s）；未实现目录节点增量补丁/共享子树。
7. **无变化重检是否 Git/Cargo**：受控与真实开发目录无变化重检为 0 外部子进程；真实 HOME/整盘若 ChangeSet 非空（自然变化）则 Dev 仍可能重跑并调用探针。
8. **完整回退触发**：ChangeSet truncated（>4096 条目/失效子树）、watcher 不可用/连续性丢失（需完整重校准）、强制全量、scope/缓存/模块 revision 不匹配、索引损坏恢复或索引版本校验失败、共享快照不可用/记录截断。模块配置变化只失效对应模块。
9. **点击扫描后多久见首批真实结果**：后端真实 `first_result_ms` HOME 45.16s、内部磁盘 75.82s、开发目录 12.29s（仍是索引提交后 Disk 派生结果）；没有实现索引提交前流式业务结果；真实 GUI 因显示 shield 未见可见窗口。
10. **为何首批结果不需等索引提交**：目标设计要求在枚举批次时流式进入统一 Inventory 并发布临时只读结果；**当前代码尚未实现该流式路径**，仍等待完整索引发布，不能给出已完成结论。
11. **临时结果如何防止错误清理**：当前只有正式发布 generation 才进入计划；计划创建/执行有身份与内容复核、保护检查和 keep 校验。Provisional/Historical/Verified 的前端临时结果状态与不可执行限制尚未实现。
12. **当前整盘首次完整扫描**：95.67s（扫描到 `/`；partial 因 289 个目录权限拒绝；excluded 1；索引 68.04s，首批 75.82s）。
13. **HOME 和整盘增量实际耗时**：真实自然变化 HOME 16.42s / 整盘 30.43s（受控零变化 5–30ms；单文件/单项目 186–637ms）。真实自然变化仍触发模块重算，不达严格 3s 目标。
14. **峰值内存主要对象**：RSS 观测 HOME 首次 925MB/二次峰值 1.14GB，整盘首次 1.16GB/二次 1.35GB；主要驻留为旧/新 `DiskScanSnapshot` 与 `SharedScanSnapshot`、索引读事务/行对象、Developer 扫描快照与 serde/IPC 中间对象。未做逐对象 heap profile，不能声称精确占比。
15. **旧 generation 何时释放**：Disk/shared 快照在 publication lock 内原子替换后，旧 Arc 在无读者时释放；索引旧 storage key 在 finish 提交后通过分块删除回收。30 次扫描无持续增长；但大库 staging/旧行清理成本高（5M 初版矩阵暴露）。
16. **持续性内存/线程泄漏**：30 次无变化重扫 + 20 次取消/重启，RSS 41,328–41,440 KiB、取消调用 0ms、最大停止 15ms、恢复扫描成功；未执行 30 分钟真实监听长稳，泄漏判断为**未完全验证**。
17. **每百万记录索引空间**：5M DB 1,538,428,928B / 5.002M ≈ 307.5MB（≈293.3MiB）/百万；1M 305.8MB（291.7MiB）/百万；目标 ≤150MiB/M 未达。
18. **5M 写入 90% 中断恢复旧结果**：独立子进程 exit 99；重开 open 2.40ms、首个摘要 0.023ms、完整校验 1.78ms，旧 generation 文件数完整保留，staging building generation 不可见；满足 ≤5s 可用目标（仅针对已执行阶段）。
19. **深层页损坏恢复**：`is_corruption_text` 精确分类后单飞 `recover_corrupt_index`，在发布锁内清理连接/监听/快照并 bump generation，隔离 main/WAL/SHM（保留最多 3 份）并写 `index-recovery.json`，重建空索引后返回 `INDEX_RECOVERED`；真实覆写页测试通过。
20. **实际扫描的内部磁盘**：启动内部卷 `/`（APFS firmlink 下包含 `/System/Volumes/Data` 用户数据），最终 run 枚举 744,007 目录、3,469,980 条目、3,293,798 唯一文件对象、3,293,863 Disk 文件/743,997 目录；排除 1、权限拒绝 289。
21. **还有哪些范围未扫描**：289 个不可访问目录（未输出路径）、被排除的 1 项、外接/网络/时间机器/虚拟/系统辅助卷（按 scope 规则跳过）、云端占位未触发下载、受保护目录；没有独立参考清单。
22. **为何未扫描**：权限边界（TCC/目录权限）、用户排除与保护策略、scope 不默认选外接/网络/系统辅助卷、禁止触发云端占位下载；未绕过系统保护。
23. **未分类空间**：本轮**未生成**真实未分类空间数值（NOT_EXECUTED），不得用总容量减已发现逻辑大小替代。
24. **最大未识别空间类别**：未生成 Top100 未分类目录/类别，无法可靠回答具体类别。
25. **跨模块候选是否重复计算**：核心 `candidates.rs` 按路径/物理对象去重测试通过；但生产 UI/命令/计划尚未接入该统一集合，因此真实清理流程仍存在各模块独立计划的 PARTIAL 风险，不能宣称已消除。
26. **同一文件多模块勾选**：模型合并为一个候选（`source_modules` 并集、风险取高、保护取保守、空间计一次）；生产 UI 动态选择未联调。
27. **目录与子文件重叠**：`create_file_plan` 将父子同时选择折叠为父项一次计费；若父目录包含重复组 keep 或受保护路径则拒绝（含嵌套）。`candidates.rs` 同样阻断父项绕过保护/keep。
28. **APFS clone 是否虚报释放**：P09–P11 真实实验显示完整 clone 只计一次共享流，部分/最后引用按内核/clone 标志保守可释放 0，不虚报；P10 部分修改后仍保守（可能低估）。
29. **勾选后预计释放是否准确**：已执行文件级 P 实验与 core 模型保守准确；但真实业务 UI 仍按各模块独立估算、全局统一选择未接入，因此 UI 汇总不能宣称整体准确。
30. **真实 Desktop 完成多少项**：独立 bundle 构建 PASS（hash 记录）、真实进程启动 PASS；由于显示会话 shield 只暴露 loginwindow/Display Shield，无可见 MuxLayer AX 树/截图，D01–D40 实际交互 0/40 通过（BLOCKED），未伪造。
31. **Windows 实际编译/原生运行**：`muxlayer-cleanup` Windows 交叉 check PASS；`muxlayer-index` 因 libsqlite3-sys 编译缺 `stdlib.h`（无 MSVC SDK）BLOCKED；Tauri Windows check 因 offline 缺 `vswhom v0.1.0` 且缺 SDK BLOCKED；原生运行 BLOCKED（无 Windows 环境）。
32. **独立审计发现的问题**：独立只读审查发现 2 个 P1（损坏恢复在 publication 锁外隔离导致并发重建竞态；Developer 对删除/重命名祖先目录的死分支漏失效）和 6 个 P2（恢复结果被丢弃导致假成功、schema 错误被误判为损坏、候选 eligible/recommended 未排除 keep/含 keep 父目录、合并后别名 ID 选择丢失、candidate 未接线却宣称单一权威、Spotlight 缓存未覆盖嵌套二进制变化）；全部已修复并有回归（REV-01..08），未发现 P0。
33. **未满足验收目标**：对象级业务增量（项目/规则/目录/文件/组）、真实首批流式业务结果与 ≤3s、整盘 ≤60s、HOME 索引 ≤35s、内存目标、5M ≤40s 与 ≤150MiB/M、崩溃矩阵其余 5 阶段、真实 Top100/未分类/独立反向对账、全局候选生产适配与 UI 动态选择、真实 Desktop D01–D40、Windows index/Tauri/原生运行、30 分钟长稳、开发目录子进程最终 216>150。
34. **是否具备进入 Batch B 条件**：PARTIAL。共享 Inventory、索引修复、安全/隔离/恢复与测试基础可复用；但对象级增量性能、全局候选真实执行链路、反向覆盖数据、真实 GUI 验收和 Windows 编译/原生项未闭合，Batch B 只能在保留上述限制的前提下启动，不能宣称无阻塞进入。

## 4. 空间对账表

真实扫描证据（最终候选 run）未导出完整逻辑/共享/未分类与全局 eligible 分解，以下只列可证明数值，不虚构未知项。

| 类别 | HOME | 内部磁盘 | 计量依据 |
|---|---:|---:|---|
| 磁盘总容量 | 460 GiB（同一 APFS 容器） | 460 GiB | `df -h /private/tmp` 运行期参考，非扫描快照 |
| 已使用空间 | 约 338 GiB | 约 338 GiB | 同上 |
| 当前可用空间 | 约 86 GiB | 约 86 GiB | 同上 |
| 已发现逻辑空间 | 未导出（unknown） | 未导出（unknown） | status_json 未输出逻辑总计 |
| 文件分配空间 | 239,727,362,048 B（223.3GiB） | 376,655,323,136 B（350.8GiB） | Disk 派生 `total_allocated_bytes` |
| 唯一物理对象空间 | 未知（对象数 2,382,936） | 未知（对象数 3,293,798） | 索引 accounting.files；空间值未导出 |
| 共享空间 | 未知（未导出） | 未知（未导出） | AccountingSummary.shared_bytes 未写入 status_json |
| 未知空间 | 未知（未导出） | 未知（未导出） | 同上 |
| 开发项目 | 1306 个项目（空间未分生态导出） | 1306 个项目 | dev 模块输出项目计数 |
| 构建产物 | 未单独导出 | 未单独导出 | 未做 Top100/生态空间汇总 |
| 应用程序 | 未单独导出 | 未单独导出 | 应用模块有发现但本轮未输出启用量/空间 |
| 应用数据 | 未单独导出 | 未单独导出 | 未纳入统一空间表 |
| 缓存 | Smart items 376（空间未单列） | Smart items 380 | Smart 扫描输出；含候选不是总缓存空间 |
| 未分类目录占用 | 未生成 | 未生成 | Top100/未分类 NOT_EXECUTED |
| 用户保护空间 | 未单独导出 | 未单独导出 | 保护规则存在但未做空间聚合 |
| 全局可选择清理 | 未接入统一 adapter（unknown） | unknown | candidates.rs 仅模型 |
| 全局推荐清理 | unknown | unknown | 同上 |
| 预计实际可释放 | unknown（仅 P 物理实验/单模块估算） | unknown | 全局选择未接 UI |
| 隔离区占用 | 0（真实扫描只读、临时 appdata 清场） | 0 | 未在真实 HOME 写入隔离区 |

区间交集/可加性说明：上述“文件分配空间”来自 Disk 对共享清单的派生；`logical_bytes` 与
`allocated_bytes`、`eligible/recommended/selected` 不可相加；未知项不能以“磁盘已用 - 文件逻辑”
推断为漏扫或可清理。

## 5. Batch B 输入（真实发现 + 明确未知）

| 类别 | 实际发现空间 | 已有规则 | 当前清理资格 | 尚缺能力 | 风险 | 优先级 |
|---|---:|---|---|---|---|---|
| Rust | 1306 开发项目（生态分项空间本轮未导出） | Developer Rust 构建产物/缓存/Worktree | 部分可清理 | 对象级项目更新、生态空间 Top100 | 构建依赖/锁/保护 | P1 |
| Node | 未单独导出（夹具覆盖 node_modules） | 是（项目/全局） | 部分可清理 | 真实空间清单、项目级增量 | 运行中项目/依赖 | P1 |
| Python | 未单独导出 | 是（venv/pip/uv 缓存） | 部分可清理 | 真实空间清单 | 环境/工具链 | P2 |
| Swift | 未单独导出 | 是（.build/DerivedData） | 部分可清理 | 真实空间清单 | Xcode 工程 | P2 |
| Go | 未单独导出 | 是（go build/mod cache） | 部分可清理 | 真实空间清单 | 工具链 | P2 |
| Java/Kotlin | 未核实 | 未见 | 未核实 | 规则与空间证据 | 未知 | P3 |
| Gradle/Maven | 未核实 | 未见/有限 | 未核实 | 规则与归属 | 未知 | P3 |
| Android | 未核实 | 未见 | 未核实 | 规则与空间证据 | 未知 | P3 |
| Xcode | 未单独导出 | 是 | 部分可清理 | 真实空间清单 | 工程数据 | P2 |
| Docker/容器 | 未核实 | 有限/未见 | 未核实 | 规则与安全边界 | 高 | P3 |
| AI 工具与模型 | 未核实 | 未见 | 未核实 | 归属/规则 | 高 | P3 |
| 浏览器 | 夹具/规则覆盖 | 是（智能缓存规则） | Smart 候选 376–380 项 | 真实空间 Top100/运行状态 | 登录/用户数据 | P1 |
| 微信、QQ等国内应用 | 未核实 | 有限/未见 | 未核实 | 归属与规则 | 高 | P3 |
| Windows 开发工具 | BLOCKED（无原生环境） | 平台代码存在 | 未验证 | Windows 运行与规则 | 未知 | P3 |
| 系统更新残留 | 未核实 | 未见/系统保护 | 不可清理 | 系统保护核查 | 高 | P3 |

说明：未实际核实的类别标为未知/未核实，不将发现文件自动当作可清理内容。真实空间价值排序
需要后续 Top100/未分类反向清单补齐。

## 6. 关键交付与验证

- 数据保护：真实 HOME/开发目录/内部磁盘全部只读；破坏性 P01–P20、回滚、损坏注入只在
  `/private/tmp/muxlayer-r9-a-final-*` 隔离夹具；未修改真实隔离区/历史/配置；未修改系统权限。
- 自动化：cleanup 33 binaries/243 passed；index 8/64；Tauri lib 2250 passed/5 ignored；
  Tauri cleanup integration 5 suites/33 passed；frontend tsc + 82 files/1144 tests + vite build PASS；
  P 矩阵 5/5；稳定性 1/1；clippy 退出 0（warnings 记录）；`git diff --check` PASS；
  `cargo fmt --all -- --check` 存在仓库既有差异（基线记录，不做无关全仓重写）。
- 结构化证据：`evidence/` 下 21 个 JSON（candidate、run-manifest、benchmark-summary、
  real-home-scan、real-internal-disk-scan、incremental-results、filesystem-access、
  subprocess-profile、memory-profile、long-running-stability、storage-benchmarks、
  crash-recovery-matrix、corruption-recovery、coverage-summary、top100-summary、
  candidate-accounting、release-experiments、desktop-results、windows-results、
  test-summary、acceptance-gates）。
- 详细主题文档：`incremental-and-performance.md`、`accounting-and-coverage.md`、
  `storage-and-recovery.md`、`desktop-acceptance.md`、`issue-and-review-register.md`、
  `acceptance-gates.md`、`integration-and-cleanup-ledger.md`、`progress.md`。

## 7. 独立复审

独立只读源码审查范围：`git diff 7675cd9..HEAD` 生产代码。发现并修复：
- **REV-01 (P1)** `recover_corrupt_index` 在 publication 锁释放后隔离/重开索引，后台 writer 可并发重建后被误隔离；已改为在 `index_db` 锁内完成隔离+重开，publication 锁只在短临界区内更新 watchers/snapshot/generation。
- **REV-02 (P1)** Developer `dev_changes_affect` 对 removed/renamed 祖先目录存在死代码跳过，旧项目根可能残留；已修复并对 removed/updated 祖先分别回归。
- **REV-03 (P2)** 恢复失败结果被丢弃并返回假 `INDEX_RECOVERED`、失败也递增计数；已改为按结果返回错误，仅在成功时更新计数。
- **REV-04 (P2)** `is_corruption_text` 把 `no such table/column` schema 错误当成损坏并可能隔离可迁移旧索引；已移除该类文本，仅按真实损坏/非数据库/加密错误触发。
- **REV-05/06 (P2)** candidate 模型 eligible/recommended 未套 keep/eligible 规则，且同路径合并丢失模块 ID 别名；已统一 blocked_reason、增补 alias 解析并新增测试。
- **REV-07 (P2)** candidates 核心模型未接生产计划链路；模块文档明确标注未接线，状态保持 PARTIAL（不制造两套“单一权威”假象）。
- **REV-08 (P2)** Spotlight 指纹未覆盖嵌套 `Contents/MacOS` 等二元替换；已加入 MacOS/PlugIns/Frameworks 子项元数据证据与回归。
全部确认项已修复并运行对应单测/集成/全量回归，无遗留 P0。

## 8. 未关闭风险与限制（必须随报告保留）

1. 对象级业务增量未实现（仅模块级选择性复用）；因此真实自然变化二次扫描仍重跑全模块。
2. 首次扫描流式业务结果未实现，真实首批结果仍等完整索引提交（45–76s）。
3. 全局候选模型未接入生产 UI/IPC/计划执行；真实全局 eligible/recommended/selected 未填。
4. 真实 Top100/未分类/独立原生参考反向对账未执行，空间对账表存在 unknown。
5. 真实 Desktop 构建/启动成功，但显示 shield 阻止所有可见窗口/AX/截图验收（D01–D40 BLOCKED）。
6. Windows：cleanup 交叉通过；index 编译缺 MSVC SDK；Tauri Windows 缺 offline crate/SDK；原生运行 BLOCKED。
7. 5M 崩溃矩阵仅执行写入 1/25/50/90% 与 staging_complete；其余阶段未执行；staging 清理成本暴露为高。
8. 内存峰值、5M 索引体积（≈293MiB/M）与构建时间（70.35s）未达标；30 分钟长稳未执行。
