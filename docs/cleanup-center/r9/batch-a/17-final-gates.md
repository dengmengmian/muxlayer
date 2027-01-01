# 17 Batch A 最终门禁（逐项证据）

状态枚举：PASS / FAIL / PARTIAL / BLOCKED / NOT_EXECUTED / NOT_APPLICABLE

| 门禁 | 状态 | 证据 / 原因 |
|---|---|---|
| A00_BASELINE_PRESERVED | PASS | 起点 `c2cbcbc`；分支 `cleanup-engine-r9`；历史提交保留；未合 main/未 push/tag |
| A01_EXISTING_FIXES_REGRESSION | PASS | `muxlayer-cleanup` 全量 228 passed；Cargo 1.98 split build-dir、硬链接 dupes、git tracked node_modules 等回归通过 |
| A02_MACOS_NATIVE_ENUMERATION | PASS | `inventory/macos.rs` getattrlistbulk + 返回位图校验 + 补查 + 克隆/ctime；测试 `bulk_detects_apfs_clone_metadata`、串并行一致 |
| A03_CANCELLABLE_PARALLEL_SCAN | PARTIAL | 带取消 `summarize_dir_cancellable_fast`/项目 sizing 并行有实测（15.657s→4.590s）；但 `disk.rs` 整盘扫描仍单线程 std 枚举，未全部切换 |
| A04_WINDOWS_NATIVE_ENUMERATION | PARTIAL | 代码实现 + `x86_64-pc-windows-msvc` cargo check 0 error；无真机运行（BLOCKED） |
| A05_WINDOWS_FILE_IDENTITY | PARTIAL | FileIdExtd 128-bit/FileIdInfo/volume serial 实现与编译；未真机；bulk nlink 明确 unknown |
| A06_WINDOWS_ALLOCATION_SIZE | PARTIAL | AllocationSize/EndOfFile/压缩稀疏标记实现与编译；未真机 |
| A07_SINGLE_FILE_INVENTORY | PARTIAL | 统一 Inventory + 持久索引落地并在 coordinator 生产使用；large/dupes/dev/smart 仍各自保留扫描路径，未做到唯一输入 |
| A08_SCAN_COORDINATOR | PARTIAL | 后端 coordinator + single-flight + 状态/取消 + 前端单请求已实现并测试；仍驱动旧模块任务而非从统一 Inventory 派生 |
| A09_SHARED_INVENTORY_DERIVATION | FAIL | large/dupes 复用 disk 快照而非 index/inventory；dev/smart 不共享；存在重复遍历 |
| A10_DEVELOPER_SCAN_OPTIMIZATION | PARTIAL | HOME dev 39.91s（基线 60.7s）；sizing 4.88s；metadata probes 49；但目标 ≤15s/20s 未达 |
| A11_EXTERNAL_PROCESS_REDUCTION | FAIL | 子进程 1,175→555（c2cbcbc 首次测 1,440）；未达 <200；剩余未消除清单见本报告 |
| A12_STREAMING_FIRST_RESULT | PARTIAL | 索引流式写入；coordinator 未在 ≤3s 发布首批模块有效结果；无 Desktop 计时 |
| A13_SQLITE_100K_BENCHMARK | PASS | `06-sqlite-benchmarks.md` 实测 100k |
| A14_SQLITE_1M_BENCHMARK | PASS | 实测 1M（写入/查询/DB/WAL/RSS/崩溃恢复） |
| A15_SQLITE_5M_BENCHMARK | PASS | 实测 5M（约 2.1GB DB、RSS 205MB；崩溃恢复耗时已记录） |
| A16_PERSISTENT_INDEX | PASS | SQLite WAL 索引实现并用于 coordinator/查询 IPC；Tauri 集成测试 |
| A17_INDEX_MIGRATION | PASS | user_version 前向迁移；保留业务表；`migration_preserves_unrelated_tables_and_reset_only_clears_index` |
| A18_INDEX_RECOVERY | PASS | 取消/崩溃回滚旧 generation；损坏库移开重建；`wal_reader_sees_previous_snapshot...` |
| A19_MACOS_FSEVENTS | PASS | 真实 FSEvents 创建/删除测试 + Tauri 共享层增量刷新；丢失标志→全量校准 |
| A20_WINDOWS_USN | PARTIAL | 查询/读取/连续性错误实现并交叉编译；未真机运行 |
| A21_WINDOWS_INCREMENTAL_FALLBACK | PARTIAL | ReadDirectoryChangesW 实现与编译；coordinator 接线未完成、未真机 |
| A22_INCREMENTAL_20_SCENARIOS | PASS | 20 场景测试 + 21 tests passed；限制：场景 9 同卷边界模拟、14 事件回放模拟、16 特权环境自动跳过 |
| A23_INCREMENTAL_FULL_SCAN_PARITY | PASS | 每场景与独立完整索引逐项（条目+聚合+Accounting）对照 |
| A24_UNIFIED_ACCOUNTING | PARTIAL | 模型/实现/测试完成；业务 eligible/recommended 与跨模块口径未全接入 |
| A25_HARDLINK_ACCOUNTING | PASS | 内外链接/去重/刷新/释放测试 |
| A26_APFS_CLONE_ACCOUNTING | PASS | 真实 clonefile 检测与释放保守修复（不虚报）；部分共享记 unknown；最后克隆保守 0 |
| A27_CROSS_MODULE_DEDUPLICATION | FAIL | 跨模块候选/跨项目去重未实现 |
| A28_SPACE_RELEASE_ACCURACY | PARTIAL | 克隆/硬链接/稀疏/隔离 purge 释放验证；15 项实验矩阵未全自动跑完，无真实清理 df 前后矩阵 |
| A29_SCAN_SCOPE_COVERAGE | FAIL | R9-009/023/030 分层范围与覆盖声明、Top100/未分类反向验证未完成 |
| A30_REAL_HOME_READONLY | PASS | 真实 HOME 只读：dev 39.9s、index 73.3s（2.44M 项）、accounting 对比；无写入 |
| A31_REAL_FULL_DISK_READONLY | PASS | 真实 `/` 只读 index：3.40M 项、721k 目录、289 错误、147.7s |
| A32_PRODUCTION_PERFORMANCE | FAIL | dev 39.9s/整盘 147.7s/子进程 555/首批结果未达；部分查询/索引指标达标 |
| A33_MEMORY_STABILITY | PARTIAL | HOME index 205MB、整盘 208MB、5M 索引 205MB；缺长时间多次扫描资源稳定性 soak |
| A34_SCAN_CANCELLATION | PARTIAL | 取消单元/集成/前端测试；未真实 Desktop 计时停止 ≤1s |
| A35_IPC_AND_PAGINATION | PARTIAL | 索引分页/摘要/小状态轮询实现；模块视图仍为既有大 JSON，前端未接新摘要分页 UI |
| A36_R8_DESKTOP_REGRESSION | NOT_EXECUTED | 无真实 Desktop 启动；仅 tsc/vitest/编译 |
| A37_REAL_MACOS_DESKTOP | NOT_EXECUTED | 未构建/启动 GUI、无 D01–D30、无截图 |
| A38_WINDOWS_CORE_COMPILE | PASS | `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` 0 error |
| A39_WINDOWS_NATIVE_RUNTIME | BLOCKED | 无 Windows 真机/VM/CI |
| A40_AUTOMATED_TESTS | PASS | cleanup 228、index 38、Tauri unified 2、tsc、vitest（见 9 节）；环境跳过显式记录 |
| A41_DATA_SAFETY | PASS | 真实数据只读；破坏性仅 TempDir；未改用户配置/工具链/权限 |
| A42_INDEPENDENT_REVIEW | PARTIAL | 独立子代理复审完成（见 16 号文档），发现项修复情况记录；非人工第三方评审 |
| A43_TEMP_RESOURCE_CLEANUP | PASS | 收尾清理 `/private/tmp` 临时夹具/DB/探针与测试进程（见 18 号台账） |
| A44_BATCH_A_OVERALL | FAIL | 未满足 Batch A 完成条件：Desktop 未验收、模块未统一复用、性能目标未达、覆盖率治理/跨模块去重未完成 |
