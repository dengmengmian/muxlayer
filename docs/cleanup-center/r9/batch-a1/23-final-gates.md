# 23 最终验收门禁（Batch A.1）

状态取值仅限 PASS / FAIL / PARTIAL / BLOCKED / NOT_EXECUTED / NOT_APPLICABLE。证据均指向本目录文档、`evidence/` 或测试输出。

| Gate | 验收内容 | 状态 | 证据 / 说明 |
|---|---|---|---|
| A1-00 | 基线和 Git 状态核实 | PASS | HEAD `d3bcf74` / tree `403b025` / main `4fba70c` 未变；分支 `cleanup-engine-r9` |
| A1-01 | 生产路径完整追踪 | PASS | `01-production-path-baseline.md` 调用图与路径矩阵 |
| A1-02 | Release 修改前基准 | PARTIAL | 采用 Batch A 同机 release 实测基线（01 第 4 节）；未在独立 worktree 重跑修改前代码 |
| A1-03 | 统一 Scan Coordinator | PASS | `unified.rs` 并发模块/复用/取消/metrics；Tauri 5 tests |
| A1-04 | 旧五阶段串行生产路径移除 | PASS | 前端单请求；后端并发模块，不再串行驱动旧任务 |
| A1-05 | 统一 File Inventory | PARTIAL | 索引使用单次原生 Inventory；disk/dev/smart 未消费它 |
| A1-06 | 磁盘分析完全接入 | FAIL | `diskj` 仍独立 `read_dir` 全量遍历；仅无变化时跳过 |
| A1-07 | 大文件完全接入 | PARTIAL | 复用 disk 共享快照，未派生自 Index；无快照时独立扫描 |
| A1-08 | 重复文件候选完全接入 | PARTIAL | 同上（哈希为必要内容确认） |
| A1-09 | 开发项目完全接入 | FAIL | 独立 discovery+sizing；仅排除规则与无变化复用接入 |
| A1-10 | 智能清理完全接入 | FAIL | 规则定向遍历；仅排除规则与无变化复用接入 |
| A1-11 | 统一并发和资源预算 | PARTIAL | 模块并发启动 + 既有有界池；无跨模块统一预算调度器 |
| A1-12 | 基础目录枚举倍率达标 | FAIL | 约 2×+（索引 + disk + dev/smart 定向遍历） |
| A1-13 | 外部子进程优化达标 | FAIL | HOME dev 实测 555（目标 <200） |
| A1-14 | SQLite 完整性能剖析 | PARTIAL | write/finish(aggregates/indexes/accounting)/WAL/RSS 阶段实测；无 CPU/IO 采样器 |
| A1-15 | 存储方案真实对照 | PARTIAL | A vs B 实时实测；C 仅分析未实现/未测 |
| A1-16 | 100k 索引基准 | PASS | 写入 0.80s ≤1s；DB 30.2MB；崩溃 0.51ms；查询达标 |
| A1-17 | 1M 索引基准 | FAIL | 写入 8.92s（>8s）；DB 305.8MB；其余（崩溃/查询/RSS 边界）达标 |
| A1-18 | 5M 索引基准 | FAIL | 写入 76.43s（>40s）；WAL/崩溃/查询/内存达标 |
| A1-19 | 索引空间目标 | FAIL | ~306 B/条目（1M 306MB / 5M 1.54GB），目标争取 ≤150MiB/M |
| A1-20 | WAL 峰值治理 | PASS | 22MB 封顶（vs 2.09GB） |
| A1-21 | generation 原子切换 | PASS | staging key 单行发布；`full_rebuild_publishes_via_staging_key_and_reclaims_old_rows` |
| A1-22 | 取消和崩溃恢复 | PASS | 崩溃恢复 0.57s（5M）；取消/中断回滚测试通过 |
| A1-23 | 数据库迁移 | PASS | v1→v2→v3；迁移保留无关表测试 |
| A1-24 | 索引损坏重建 | PARTIAL | 整库损坏/缺表移开重建 PASS；结构检查强化；大库深层页损坏仍仅查询时暴露，缺查询期自动重建钩子（R9-050） |
| A1-25 | FSEvents 真实监听 | PASS | 真实创建/删除事件测试 + Tauri 事件增量测试 |
| A1-26 | 增量传播至业务模块 | FAIL | 仅无变化复用；有变化业务模块仍全量重跑（I35–I39） |
| A1-27 | 40 个增量场景 | PARTIAL | 20 PASS / 11 PARTIAL / 5 FAIL / 4 NOT_EXECUTED（17 文档） |
| A1-28 | 全量与增量一致性 | PASS | 索引 24 场景逐项 parity 测试通过 |
| A1-29 | watcher 不可用安全回退 | PASS | 强制全量 + watcherUnavailable；Tauri 测试 |
| A1-30 | 用户排除完整生效 | PARTIAL | 索引全量/增量/事件过滤/disk/large/dupes 有测试；dev（含 dev_roots 被 resolved 覆盖）/smart 注入完成但无端到端断言 |
| A1-31 | 扫描覆盖与错误记录 | PASS | CoverageRecord + record_error 分类/样本；索引与 Tauri 测试 |
| A1-32 | 多 Scope 统计正确 | PASS | canonical_scopes + includedInTotal；跨 scope 同 inode 物理去重仍限制说明 |
| A1-33 | 统一 Accounting 基础 | PARTIAL | 索引 Accounting + 模块摘要合并；eligible/recommended 业务口径未统一 |
| A1-34 | 跨模块候选去重基础 | FAIL | 未实现全局候选身份合并（R9-035/036 遗留） |
| A1-35 | Windows 原生枚举接线 | PARTIAL | 原生枚举代码已有且 `muxlayer-cleanup` 交叉编译 PASS；index/Tauri 未编译，真机 BLOCKED |
| A1-36 | Windows USN 接线 | PARTIAL | `WindowsChangeWatcher` 源码接线；未编译/未运行 |
| A1-37 | Windows ReadDirectoryChangesW 接线 | PARTIAL | 同上 |
| A1-38 | Windows cleanup 编译 | PASS | `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` 0 error |
| A1-39 | Windows index 编译 | BLOCKED | bundled SQLite cc-rs 交叉缺少 MSVC `stdlib.h`（未删除真实 SQLite） |
| A1-40 | Windows Tauri 编译 | NOT_EXECUTED | 依赖 A1-39 与 Windows SDK |
| A1-41 | Windows 真机运行 | BLOCKED | 无 Windows 主机 |
| A1-42 | Windows 验收包 | PASS | `scripts/cleanup-engine-audit/windows/` 全部脚本与 README 已补 |
| A1-43 | 首批有效结果 ≤3s | NOT_EXECUTED | 机制（模块 done 即刷新）已实现；无真实 Desktop 时序测量，首次全盘索引提交前无中间结果 |
| A1-44 | 扫描反馈 ≤200ms | NOT_EXECUTED | store 同步置 running；无 GUI 测量 |
| A1-45 | 已有结果打开 ≤300ms | NOT_EXECUTED | 后端摘要 0.05ms；无 Desktop 测量 |
| A1-46 | 无变化重检 ≤3s | NOT_EXECUTED | 后端快速复用路径存在；无真实规模 GUI 测量 |
| A1-47 | 少量增量 ≤5s | NOT_EXECUTED | 仅索引层机制验证；无真实规模测量 |
| A1-48 | HOME 开发扫描 ≤15s | FAIL | 实测 49.31s（Batch A 39.91s，负载波动；代码路径未改） |
| A1-49 | HOME 文件扫描目标（争取 ≤35s） | FAIL | 实测 46.19s（Batch A 73.3s，-37%） |
| A1-50 | 内部磁盘扫描 ≤60s | FAIL | 实测 85.85s（Batch A 147.7s，-42%） |
| A1-51 | 取消响应与实际停止 | NOT_EXECUTED | 逻辑与前端测试存在；无真实运行时计时 |
| A1-52 | 内存与资源占用 | PARTIAL | RSS/M：5M 合成 ~96MiB、HOME ~115MiB、磁盘 ~107MiB（≤150）；1M 合成 150.1MiB 略超边界 |
| A1-53 | 前端流式结果 | PASS | store 模块 done 即时刷新 + 索引就绪刷新概览；测试覆盖 |
| A1-54 | partial 状态正确 | PASS | 后端/前端测试；coverage partial 映射 |
| A1-55 | IPC 与分页 | PASS | 分页查询基准（1M 2.3ms / 5M 46.7ms）+ 小状态轮询；无 GUI 验证 |
| A1-56 | 真实 Tauri Desktop 启动 | NOT_EXECUTED | 未启动真实 GUI 会话 |
| A1-57 | Desktop D01–D30 | NOT_EXECUTED | 18 文档逐项记录 |
| A1-58 | 文件安全回归 | PASS | `muxlayer-cleanup` 228 tests 全通过；未改安全判定路径 |
| A1-59 | 故障注入 | PARTIAL | 索引损坏/崩溃/取消/排除已测；磁盘满/只读/运行中 watcher 等未注入（20 文档） |
| A1-60 | Cleanup Rust 全量测试 | PASS | 228 passed / 0 failed |
| A1-61 | Index Rust 全量测试 | PASS | 46 passed / 0 failed |
| A1-62 | Tauri 测试 | PASS | cleanup_r9_unified 5 passed；未运行 Tauri 全量测试 |
| A1-63 | Frontend 测试 | PASS | tsc PASS；全量 vitest 82 files / 1143 passed |
| A1-64 | R9-037～045 逐项关闭 | PARTIAL | 038/039/040/041/042/044/045 FIXED；037/043 PARTIAL（21 文档） |
| A1-65 | 独立复审 | PASS | 独立子代理完成代码级复审，列出 14 项问题 + 4 项疑问（22 文档） |
| A1-66 | 复审问题修复及复验 | PASS（Windows 项除外） | 2–14 项已修复并回归；#1 Windows watcher 按复审重写但本机无法编译/运行，保留 PARTIAL |
| A1-67 | 最终统一候选验证 | PARTIAL | 自动化候选通过；Desktop/Windows/部分性能未达 |
| A1-68 | 临时资源清理 | PASS | 见 25：基准临时目录已删除、无残留进程 |
| A1-69 | 本地分支提交完整 | PASS | cleanup-engine-r9 本地提交（见 25 最终哈希），未 push/tag/release |
| A1-70 | main 未改动 | PASS | `main` 仍为 `4fba70c` |
| A1-71 | Batch A.1 Overall | **PARTIAL** | 缺陷与索引恢复重大改善；统一枚举/业务模块增量/空间与 5M 写入目标/Windows 运行时/真实 Desktop 未完成 |
