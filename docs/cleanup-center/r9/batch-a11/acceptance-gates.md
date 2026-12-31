# Batch A.1.1 验收门禁

| Gate | 状态 | 证据 |
|---|---|---|
| A111-01 Git 基线确认 | PASS | 初始 HEAD b45bf42；分支 cleanup-engine-r9；main 4fba70c 未变 |
| A111-02 修改前生产路径追踪 | PASS | Batch A.1 文档 01/05 与当前源码核对 |
| A111-03 跨模块文件访问指标 | PASS | `access.rs` + `access_metrics_test`；诊断仅按需开 |
| A111-04 Shared Inventory 公共读取契约 | PARTIAL | `derive.rs` 按 generation 读取 + `data_scope_key`；未抽象独立 `InventoryReader` trait |
| A111-05 持久索引读取版本一致性 | PASS | `derive_views` 返回各 scope active generation；快照/磁盘使用同一 generation 集合 |
| A111-06 Disk 完整迁移 | PASS | `derive_views` 构造 DiskScanSnapshot；协调器 install；derive_test 零目录枚举 |
| A111-07 Large 完整迁移 | PASS | 共享快照派生 + `start_large_scan_from_inventory`；测试目录枚举 0 |
| A111-08 Dupes 候选完整迁移 | PASS | 共享快照派生 + `start_dupes_scan_from_inventory`；内容确认保留 |
| A111-09 Developer discovery 完整迁移 | FAIL | 仍 `WalkDir` discovery |
| A111-10 Developer sizing 完整迁移 | FAIL | 仍逐项目 inventory walk |
| A111-11 已有生态资产发现迁移 | FAIL | ecosystem WalkDir/递归未迁移 |
| A111-12 Smart 完整迁移 | FAIL | rules 仍定向遍历 |
| A111-13 旧独立全盘生产路径消除 | FAIL | dev/smart 独立路径仍在；disk/large/dupes 已消除 |
| A111-14 单模块入口统一 | PARTIAL | 统一协调器入口切换；单模块旧命令仍可独立扫描（含旧辅助入口） |
| A111-15 基础扫描倍率 ≤1.2× | FAIL | Disk 变 0，但 dev discovery/sizing + smart 仍枚举；未达 |
| A111-16 共享文件事实版本一致 | PARTIAL | 索引/Disk/Large/Dupes 同 generation；Dev/Smart 不同源 |
| A111-17 已有索引直接派生 | PASS（Disk/Large/Dupes） | 派生仅读 SQLite；Dev/Smart 未实现 |
| A111-18 无变化业务缓存复用正确 | PARTIAL | 复用条件收紧（scope root/smart scope/generation）；无真实 GUI 验证 |
| A111-19 索引变化后旧结果正确失效 | PARTIAL | monitor bump + clear snapshot + dev stale；无自动化事件集成测试 |
| A111-20 后台事件消费后重新扫描正确 | PARTIAL | 机制已实现，缺端到端测试 |
| A111-21 多 scope 缓存隔离 | PASS | disk/large/dupes scope fingerprint + dev roots + smart scope fingerprint |
| A111-22 用户排除范围正确 | PASS | 继承 A.1 全链路排除测试；派生基于排除后的索引 |
| A111-23 取消与资源释放 | PASS | derive 支持 cancel；既有取消测试通过 |
| A111-24 硬链接与克隆回归 | PASS | cleanup 229；derive_test 硬链接去重/重复别名 |
| A111-25 Git 与 Cargo 保护回归 | PASS | cleanup 测试全通过（未改保护路径） |
| A111-26 现有清理安全链回归 | PASS | cleanup 229；独立调用仍执行前复核 |
| A111-27 新旧业务结果对照 | PASS（Disk/Large/Dupes） | derive_test 对照索引计数/大文件/重复组；Dev/Smart 未迁移 |
| A111-28 无额外完整内存文件树 | PASS（派生） | 派生直接将 DiskNode/SnapSnapshot 构造为一次表示，无二次完整树副本；Dev/Smart 仍各自内存状态 |
| A111-29 无数据库逐文件查询退化 | PASS | derive 为流式查询；仍有 per-entry 循环但无逐文件 SQL；Dev/Smart 未走 DB |
| A111-30 macOS 真实只读扫描 | NOT_EXECUTED（本轮） | 上轮真实只读基线保留；本轮仅自动化夹具 |
| A111-31 HOME 真实生产服务基准 | NOT_EXECUTED | 无真实协调器运行时采集 |
| A111-32 内部磁盘真实生产服务基准 | NOT_EXECUTED | 同上 |
| A111-33 Windows 公共架构接入 | PARTIAL | derive 使用公共索引/Git 无关层，Windows 枚举/索引结构共用；未交叉编译验证新 derive |
| A111-34 Windows Cleanup 编译 | PASS（既有） | 本批次改动 cleanup 后需重跑；见交付前复跑 |
| A111-35 Windows Index 编译 | BLOCKED | 既有 bundled SQLite 交叉限制 |
| A111-36 Windows 原生运行 | BLOCKED | 无 Windows 主机 |
| A111-37 Cleanup Rust 全量测试 | PASS | 229 passed |
| A111-38 Index Rust 全量测试 | PASS | 49 passed（含 derive 3） |
| A111-39 Tauri 集成测试 | PASS | cleanup_r9_unified_test 5 passed |
| A111-40 前端相关回归 | PASS | tsc PASS；相关 9 文件 50 tests PASS |
| A111-41 R9-037 关闭 | FAIL/PARTIAL | Disk/Large/Dupes 完成；Dev/Smart 未完成 |
| A111-42 R9-059～062、067 复验处理 | PARTIAL | 059/061/064/067 代码修复；060 PARTIAL；062 基础设施完成 |
| A111-43 独立代码复审 | PASS | 独立子代理确认 6 项 P1（无 P0），全部处理/核实 |
| A111-44 复审问题修复及复验 | PASS | 5 项 P1 修复 + 1 项核实不成立；derive 新增 package/system-metadata 测试通过 |
| A111-45 最终统一候选验证 | PARTIAL | 自动化通过；核心迁移未完成 |
| A111-46 临时资源清理 | PASS | 见 cleanup-ledger.json；无残留日志/进程/worktree |
| A111-47 本地分支提交完成 | PASS | 本地提交，未 push/tag/release |
| A111-48 main 未修改 | PASS | main 仍 4fba70c |
| A111-49 Batch A.1.1 Overall | **PARTIAL / SINGLE_PASS_SCANNING = FAIL** | 核心目标未完全达成：Dev/Smart 未迁移 |
