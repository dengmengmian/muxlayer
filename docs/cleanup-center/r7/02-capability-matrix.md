# 能力矩阵（R7 实现 vs 证据）

| 能力 | 实现位置 | 状态 | 证据 |
|---|---|---|---|
| 统一 ScanScope（EntireMac/Home/Volumes/Directories/Exclusions） | `crates/muxlayer-cleanup/src/scope.rs`；`src-tauri/src/cleanup/scope_api.rs`；`ScanScopeSelector.tsx` | 实现+pre-final 真实通过；最终 GUI 未重验 | R7-SCOPE 33/33；core scope 测试 |
| 卷发现与跳过分类（内部/外接/网络/虚拟/Time Machine/system） | `scope.rs::discover_volumes`；`disk.rs` mount table cache | 已实现（真实全盘 1/14 卷、单启动卷可扫） | 真实全盘 coverage；截图 |
| APFS 卷组/firmlink/挂载边界去重 + visited inode | `disk.rs` visited_dirs/mount boundary | 已实现 + core 测试 | 真实全盘目录/文件未重复；core |
| 云占位（SF_DATALESS）保护 | `fsmeta.rs::is_dataless`；`dupes.rs`/`large.rs` 跳过 | 已实现 + 测试 + 真实全盘 53,372 | core 云占位测试；真实覆盖率 |
| 非 UTF-8 路径保护 | `disk.rs`/`snapshot.rs` 跳过计数；`fileplans.rs`/`fileops_unix.rs` 拒绝 | 已实现 + 测试 | core/Tauri 测试 |
| 共享扫描快照（目录索引+文件名、>=256KiB、flags/coverage/meta） | `snapshot.rs`；`disk.rs` SnapshotBuilder | 已实现 + 测试 + 真实全盘复用 | core 8/8；真实 large 1.17s/dupes 复用 |
| 大文件模块快照派生 | `large.rs::scan_large_from_snapshot`；`largej.rs` | 已实现 + 0 枚举测试 + R7-SCOPE/真实全盘 | core；R7-SCOPE；真实 1.168s |
| 重复文件模块快照派生 + 逐字节确认 | `dupes.rs`；`dupesj.rs` | 已实现 + 测试 + 真实全盘只读（111 组/53 硬链接） | core 变异字节负控；真实全盘 |
| 重复文件执行前保留副本/身份复核 | `fileplans.rs`；`fileops_unix.rs` | 已实现 + 测试 + R7-SCOPE 3 副本移 1 留 2 | core/Tauri；R7-SCOPE |
| 覆盖报告/权限诊断/FDA 跳转 | `snapshot.rs` ScanCoverage；`CoverageCard.tsx`；`scope_api`/platform open FDS | 已实现 + pre-final UI（部分/完整） | 截图 disk-partial/complete；真实全盘 |
| 增量刷新 + 缓存失效 + generation fence | `snapshot.rs::incremental_refresh`；`scope_api::incremental_refresh_scope`；`diskj.rs` | 最终自动化测试通过；Desktop 未最终验收 | core 测试；审计修复 commit |
| 统一磁盘任务锁/Arc 结果/取消/分页/overview+mount 缓存 | `diskj.rs`/`largej.rs`/`dupesj.rs`/`shared.rs` | 最终自动化通过；pre-final 真实全盘验证内存/复用 | core/Tauri 测试；真实全盘峰值 745.3 MiB |
| 应用图标 88pt+pool+串行有界缓存 + 前端 LRU | `platform.rs`；`AppsPage.tsx` | pre-final Debug 实测 13GB→210MiB；最终 GUI 未复测 | R7-MEM-01-DEBUG 13/13 |
| 应用发现缓存/并发/mdls TTL | `app.rs`；`platform.rs` | 已实现 + 自动化；最终未实测刷新 | pre-final 缓存刷新 514.5ms |
| 清理计划/隔离区/恢复/DB 错误传播/reconcile | `fileplans.rs`；`store.rs`；`fileops_unix.rs` | 自动化测试最终通过；真实隔离恢复 pre-final 通过 | `cleanup_r7_test` 4/4；R7-SCOPE |
| 测试隔离（独立 bundle id + sentinel） | 构建配置 + `r7lib.py`；生产 sanitize | pre-final 实测 0 变化；最终代码逻辑未改 | R7-SCOPE/MEM/REAL sentinel；`cleanup_r7_test` |
| 验收工具可追踪 | `scripts/cleanup-acceptance/` | 已提交 | git tracked 39 文件；Swift 源 |
| 真实全盘只读性能/内存/覆盖 | `disk.rs` 1M nodes；snapshot；diskj | pre-final Debug 20/21（脚本 bug 已修）；最终被锁屏阻塞 | 真实全盘实测/evidence JSON |
| 30k 性能 | 快照复用/缓存/前端 debounce | 旧 Release 构建 3 项达标；最终未重跑 | pre-final perf evidence |
| 历史 36/454 完整验收 | 旧脚本 | 未完成，如实 PARTIAL/NOT_RUN | 16/25 文档 |

## 门禁结论引用

- 详见 `final-gates.json`；只有 `PASS` 项表示有对应最终源码/自动化或 pre-final 真实证据且无未解决失败；`PARTIAL`/`BLOCKED`/`NOT_RUN_FINAL` 项不计为通过。
