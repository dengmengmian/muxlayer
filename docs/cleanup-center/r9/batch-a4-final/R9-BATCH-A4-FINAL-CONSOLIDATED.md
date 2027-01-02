# R9 Batch A4 Final Closure — 合并报告

**结论：PARTIAL。** 本轮实际完成的四个新增问题修复重点是 F1-02（轻量应用证据安全）、F1-03（结构化进程计量 + 消除扫描路径应用探针）、F1-04（Cargo 夹具隔离彻底修复 sccache/incremental 失败）、F1-01 的旧入口统一与全局页降级；引擎侧完成 Large 对象级增量与 Cargo/git 探针缓存；其余 REAL 性能/内存/空间/对账/Desktop/Windows/独立复审仍有明确未完成项。

- 实际起始：`main` @ `7440a69`（tree 与 `0d4bc71` 相同；A4 已合入 main；旧 `cleanup-r9-a4` 分支不存在）。从 `7440a69` 创建本地 `cleanup-r9-a4`；`main` 未改动。
- 代码候选：`3583e39d0d6c966345a13adb4366c92bf7dd66e4` / tree `eb890f538a4be835ebba2a028231c82437b83a48`。
- Git：未 merge main、未 push、未 tag、未 release、未替换系统 MuxLayer。
- 详细文档：`progress.md`、`00-executive-summary.md`、`01`–`29` 分项；脱敏真实基准证据：`evidence/real-benchmarks-round1.json` 及 Round 2/3 汇总见 `24-final-performance.md`。

## 关键修复（对应新增四问题）
1. **F1-01 全局候选重复操作（PARTIAL）**：全局页移出子导航（保留可选路由）；加载时回填后端共享选择；跨路由不再清空 Dev 选择；Smart/Large/Dupes 计划创建改走 `globalPlanCreate`（alias id，统一保护/keep/父目录/物理去重）。未完成页面间选择同步、统一底栏/查看已选、Dev 旧 PlanDialog 接入。
2. **F1-02 轻量应用发现安全（PASS 核心）**：新增 `ApplicationEvidenceState` 与保守 `evidence_state_for`；轻量刷新不跑 codesign/mdls/证据树，claims_complete=false；关联扫描按目标应用按需解析 group claims（无 App Group 不探测其它应用；Unknown 保守 shared）；`enrich_apps` 按请求应用富化并缓存指纹；AppsPage 用 IntersectionObserver 仅富化可见行。测试：app_light_discovery(0子进程)、r3_app 7、r4_smart 差分 7。
3. **F1-03 进程计量与成本转移（PARTIAL/PASS）**：`ProcessRecord`/`ProcessContext` 覆盖 program/consumer/phase/reason/匿名 id/cache/时间/耗时/exit/cancel/timeout/spawn_error；线程上下文传播；ScanMetrics.process_summary；reason 覆盖 cargo/git/codesign/mdls/pkgutil/launchctl/ecosystem/cleanup command。真实子进程 dev 94 / HOME 114 / internal 115；扫描路径无 codesign/mdls。未做逐项目持久化 trace。
4. **F1-04 sccache 与 Cargo 测试环境（PASS）**：共享 `CargoFixtureEnvironment` 隔离 CARGO_HOME、清 wrapper/继承增量/target/build-dir、固定工具链、真实 incremental 语义；接入所有相关测试；新增 5 项环境测试；`rust_profile_test` 5/5 通过（两种调用环境）。
5. **引擎（F3）**：Large 对象级增量（索引按路径查询，`objects_updated/reused`；目录/硬链接/占位/截断安全回退）；Cargo metadata 缓存（manifest/lock/pin/ancestor config 签名）；git ls-files 缓存（index/config/HEAD 签名）；cargo version 缓存。测试与 controlled 单大文件 159ms、单项目 482ms 为证。Disk 全树退役、目录节点增量、完整 Workspace/Repository/Worktree/Asset 依赖图未完成。

## 真实基准（Release，Round1；完整 3 轮见 24）
| 数据集 | wall s | index s | derive s | 子进程 | 峰值 RSS MiB |
|---|---:|---:|---:|---:|---:|
| 真实开发目录 | 17.46 | 9.29 | 0.87 | 94 | 327.2 |
| 真实 HOME | 56.91 | 41.11 | 2.89 | 114 | 748.3 |
| 真实内部盘 | 87.63 | 67.93 | 4.27 | 115 | 1145.2 |
v2 对照：18.57/62.86/91.16s；子进程 110/206/137；RSS 310/828/1098MiB。指标仍未达标，保留 FAIL/PARTIAL。

## 测试汇总
- cleanup 38 binaries 267 passed；index 80 passed；Tauri lib 2308 passed/5 ignored；Tauri cleanup 集成 39 passed；python coverage script 3 passed；`tsc --noEmit` PASS；全量 vitest 83 files/1148 tests PASS。
- Windows：`muxlayer-cleanup` msvc cross-check PASS；`muxlayer-index` BLOCKED（缺 MSVC SDK stdlib.h）。
- Desktop：`CGSSessionScreenIsLocked=Yes`，D01–D40/D41–D55 0 项执行，BLOCKED。

## 未完成与停止说明
按任务要求停止条件未全部满足，但本会话执行范围已覆盖代码修复、真实基准、自动化回归与脱敏证据；未完成项均在 issue register/gates 明列，未用通过声明替代证据，未修改 main/真实数据/系统配置。
