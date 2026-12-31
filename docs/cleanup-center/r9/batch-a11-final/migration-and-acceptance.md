# R9 Batch A.1.1 Final — 迁移与验收矩阵

日期：2027-01-01　基线：`e507c76`　分支：`cleanup-engine-r9`

## 1. 五模块迁移矩阵

| 模块 | 修改前数据来源 | 修改后数据来源 | 独立基础枚举 | 结果版本 | 正确性 |
|---|---|---|---:|---|---|
| Disk | `start_disk_scan` 文件系统遍历 / 旧 Disk snapshot | `derive_views` 从 SQLite 活跃 generation 派生 `DiskScanSnapshot`，`install_derived_disk_snapshot` 安装 | 0（受控测试断言；真实扫描 consumerDirectoryVisits.disk=0） | 绑定 `InventoryVersion` + 捕获 generation，`disk_state` 校验 persisted version | PASS（fixture/真实 HOME/磁盘） |
| Large | Disk 共享快照（旧扫描仍有独立 fallback） | 协调器 `start_large_scan_from_inventory` 仅消费派生共享 `ScanSnapshot`，无快照返回 `INVENTORY_SNAPSHOT_UNAVAILABLE` | 0 | 共享快照携带 `InventoryVersion`，复用前 `verify_inventory_version` | PASS |
| Dupes | Disk 共享快照；候选确认 SHA-256 | 同一派生共享快照 + `scan_duplicates_from_snapshot`；内容抽样/SHA-256 保留为真实验证 | 0 | 同上 | PASS（重复组/硬链接别名/2MiB 夹具） |
| Developer | 独立 `WalkDir` discovery + 每项目 `walk_inventory_with_sink` sizing + ecosystem `WalkDir/read_dir/tree_snapshot` | `IndexInventorySource.find_markers` + `size_projects`（一次 scope SQL 线性遍历）+ ecosystem/rustmod 消费 `InventorySource` | 0 | 扫描绑定 index source version；发布前校验 persisted version | PASS（Node/Python/Swift/Rust；真实开发目录 616 项目） |
| Smart | `read_dir`、`WalkDir`、`summarize_dir`、`tree_snapshot` 按规则独立扫描 | 全部 13 条规则改为 `scan_smart_with_source`：`list_dir/summary/files_below/find_markers/asset_tree`；trash info 也走 source | 0（app_cache/app_logs 等测试；真实扫描 consumerDirectoryVisits.smart=0） | `SmartScanCache` generation + scope_fingerprint；发布前 `verify_inventory_version` | PASS（受控旧/新结果一致，保护/默认选择回归） |

## 2. 关键架构实现

1. **统一读取契约** `muxlayer-cleanup::inventory_source`：
   - `InventorySource`：`inventory_version / list_dir / summary / files_below / find_markers / asset_tree / size_projects`。
   - `PathFacts` 明确 `accessible/size_known/error`；区分 `out_of_scope`、`not_found_in_inventory`、`inventory_partial`、`symlink`。
   - FS 实现仅用于旧调用/测试；生产检索实现为 `muxlayer-index::inventory_source::IndexInventorySource`。
2. **固定版本读取**：
   - `derive_views` 在单个 `BEGIN DEFERRED` 读事务内查询 scope key、目录、`.git` 标记、entries/objects；返回 `InventoryVersion`（scope、root、volume、storage_key、active generation、root_dir_id、coverage_partial）。
   - `IndexInventorySource` 新建即固定读事务，持有同一 connection 到 scan 结束；DML 发布新 generation 后旧读不变（测试）。
3. **发布校验**：
   - `verify_inventory_version` 逐 scope 校验 active_generation、storage_key、volume、root_dir_id。
   - 协调器派生后校验 shared generation 与 persisted version，再安装 Disk 与共享快照。
   - `prepare_shared_inventory` 采用 prospective generation + CAS，失败/取消保留旧快照。
   - DiskCache 与 SharedScanSnapshot 保存 `InventoryVersion`，复用前重新校验；失败标 stale。
4. **身份模型**：
   - `FileIdentity/ScanIdentity` 增加 `ino_hi`；`SnapDir/SnapFile/LargeFile` 保存 `ino_hi`；`ObjectIdentity` 抽象卷+128 位对象。
   - SQLite INTEGER 有符号存储按位 `as i64`/`as u64` 往返，不再 `.max(0)` 归零。
   - 硬链接物理去重 key 为 `(volume_id, hi, lo)`，跨 scope 全局一次，多路径在快照中保留。
   - 索引为 symlink 创建 kind=2 对象保存身份/mtime，派生 TreeSnapshot 可执行 `delete_tree` 校验。
5. **Developer 迁移**：
   - marker 查询限定 kind 0/1、递归 CTE 剪枝 `node_modules/target/.build/.venv/venv/__pycache__/.next/.nuxt/.turbo/.git`；`CROSS JOIN` 强制 `(scope_fingerprint,parent_id)` 覆盖索引，修复 SQLite 选坏计划的 O(N²)。
   - 项目归属沿用 seed/nested_exclude 语义；一次读取 scope entries/objects，按 owner 分类 build/deps/other/source；硬链接每项目首次计一次。
   - Rust target profile 发现/统计、incremental 列表与 deps/fingerprint/build 快照改走 source；`unit_snapshot`/对象文件内容校验仍为必要安全验证。
   - Node/Python/Swift 资产与全局缓存（Cargo/npm/pnpm/Yarn/Go/pip/uv/Electron）改走 source；`Go` 探针隔离 HOME，避免写入用户 telemetry。
6. **Smart 迁移**：
   - 全部规则：app_cache、cache_generic、app_logs、crash_reports、user_temp files/dirs、browser(chrome/chromium/edge/brave/firefox)、installers、leftovers。
   - 保留：运行中应用阻断、保护/排除、敏感 bundle、浏览器运行阻止、日志默认不选、temp batch_allowed=false、symlink 跳过、incomplete coverage 保守阻断。
   - 索引绑定 resolved roots 及索引内全部活跃 scope；缺失/越界路径产生 warning，不静默伪成功。
7. **生产入口统一**：
   - `cleanup_scan_start` / `cleanup_smart_scan_start` / `cleanup_disk_scan_start` / `cleanup_large_scan_start` / `cleanup_dupes_scan_start` 均先 `prepare_shared_inventory`；Legacy job 函数仅保留测试/对照。
   - `cleanup_scope_incremental_refresh` 改走统一准备路径（保留旧 `incremental_refresh_shared` 供历史测试）。
8. **缓存失效**：
   - 后台 monitor：incremental 成功后 bump generation + clear snapshot + `mark_dev_stale`。
   - explicit refresh/reset 同样失效。
   - 协调器 no-change fast path 要求五模块缓存 generation/scope 一致；E2E 验证无变化 skip、后台 watcher 更新后必须重派。
9. **部分覆盖**：
   - Index source 检测 active coverage（`load_coverage`）；partial scope 的 summary/list 返回不可访问，`asset_tree` 返回 `inventory_partial`，Developer sizing 记录不完整错误 → 模块 partial/incomplete，避免不安全清理。

## 3. 自动化验证统计

| 套件 | 结果 |
|---|---|
| `muxlayer-cleanup` | 229 passed / 0 failed（32 test binaries，无 skip） |
| `muxlayer-index` | 56 passed / 0 failed（lib 4 + derive 5 + incremental 24 + index 18 + inventory_source 5） |
| Tauri 集成 | 7 passed / 0 failed（`cleanup_r9_unified_test` 5 + `cleanup_r9_a11_final_test` 2） |
| Frontend | `tsc --noEmit` PASS；vitest 82 files / 1143 passed |
| Windows cleanup 交叉编译 | PASS（`cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline`） |
| Windows index 交叉编译 | BLOCKED（bundled SQLite cc-rs 缺 MSVC `stdlib.h`；未改功能/未用假实现） |
| Windows 真机运行 | BLOCKED（无 Windows host/VM/runner） |
| 真实性能基准（release ignored tests） | 5/5 执行成功（见 benchmark-summary.json） |
| `git diff --check` | PASS |
| `cargo fmt --all -- --check` | FAIL（仓库既有格式差异；本轮新文件基本遵循 rustfmt，未做无关全仓格式化） |

新增回归测试（重点）：
- `inventory_source_test.rs`（5）：Smart 全套规则旧/新结果一致且 0 枚举；Developer Node/Python/Swift 旧/新一致且 0 枚举；Rust 项目 Inventory 迁移且 0 枚举；app_cache/app_logs 保护与默认选择；固定 generation 读事务隔离；索引派生 TreeSnapshot 执行级 `delete_tree`（含 symlink）。
- `derive_test.rs`（+2）：128 位高位身份往返/不归零；Windows `(hi=1/2/3, lo=100)` 区分 + 跨 scope 同对象去重 + generation 校验失效。
- `cleanup_r9_a11_final_test.rs`（2）：真实生产协调器五模块单 Inventory E2E（含 no-change skip、watcher 更新失效）；单模块入口共享准备 Inventory 测试。

## 4. 真实生产协调器性能（release，单次实测）

环境：macOS arm64（Darwin 25.6.0），8 CPU，16 GiB RAM，内部 APFS；索引与 appdata 在临时目录；真实用户目录只读；诊断模式开启（用于唯一目录/倍率统计，带额外元数据开销）。

| 场景 | 首次完整（wall） | 索引阶段 | Disk 派生 | 首有效结果 | 无变化/二次扫描 | 外部子进程 | 峰值 RSS | 索引大小 | WAL 峰值 | 枚举倍率 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Dataset A 多生态夹具 | 3.67s | 32ms | 0ms | 2.65s | 0.56s（incomplete fast path/未 skip） | 45 | 61 MiB | 0.72 MiB | 小 | 1.0 |
| Dataset B 100k 文件 | 4.26s | 684ms | 71ms | 3.52s | **12ms（全部 skipped）** | 46 | 74 MiB | 40.7 MiB | 小 | 1.0 |
| 真实 `~/Develop/app` | 23.09s | 9.29s | 0.78s | 13.14s | **117ms（全部 skipped）** | 571 | 226 MiB | 271 MiB | 55 MiB | 1.0001 |
| 真实 HOME | 88.68s | 61.17s | 5.08s | 69.10s | 145.32s（incremental，真实事件） | 643 | 507 MiB | 985 MiB | 193 MiB | 1.0039 |
| 真实内部磁盘（默认 Entire Mac） | 106.06s | 77.56s | 4.69s | 84.87s | 41.57s（incremental） | 644 | 1.18 GiB | 1.41 GiB | 250 MiB | 1.1104 |

说明：
- HOME 覆盖 377,696 目录 / 2,466,250 文件（3 个权限拒绝），磁盘覆盖 734,690 目录 / 3,428,008 文件（289 权限拒绝），两者 coverage 均为 `partial`，最终 scan state 为 `partial` 并带 `PARTIAL_COVERAGE`；这是真实只读权限边界，未伪造 complete。
- 磁盘首次倍率 1.1104（≤1.2）；原因是全盘路径/卷边界下 inventory 枚举重试/重枚举，仍符合目标。
- 外部子进程 571–644，未达 `<200`；主要为数百项目所需的必要 Git/Cargo 探针（64–75 Cargo、481 Git、86–88 其他），未通过削减安全证据强行降低。
- HOME/磁盘的“无变化”运行在真实环境中收到后台文件变化事件，执行增量索引刷新并重新派生模块，不是快速 skip；100k/开发目录夹具无真实事件时 skip 12ms/117ms。
- 目标对照：HOME 索引 ≤35s FAIL（61.2s）；HOME 完整 ≤60s FAIL（88.7s）；整盘完整 ≤60s FAIL（106.1s）；HOME 开发分析 ≤15s FAIL（19.5s；真实开发目录 dev 模块 9.9s PASS）；首有效结果 ≤3s FAIL；外部子进程 <200 FAIL；基础枚举倍率 ≤1.2 PASS；100k 完整扫描实测 4.26s；无变化 12ms–117ms PASS（夹具）。

## 5. 最终门禁表

| ID | 结果 | 依据 |
|---|---|---|
| F01 | PASS | 基线/分支核实 |
| F02 | PASS | `InventorySource` 契约与双实现 |
| F03 | PASS | 128-bit 身份测试、snapshot/identity 字段 |
| F04 | PASS | 公共层 Windows hi/lo 测试 |
| F05 | PASS | derive/source 读事务 + 固定 generation 测试 |
| F06 | PARTIAL | prepare CAS + 发布校验；协调器校验→安装非同一互斥段 |
| F07 | PASS | 跨 scope 硬链接测试 |
| F08 | PASS | Disk 派生 0 枚举 |
| F09 | PASS | Large 仅消费共享快照 |
| F10 | PASS | Dupes 仅消费共享快照 |
| F11 | PASS | Developer discovery 迁移 + 0 枚举测试 |
| F12 | PASS | Developer sizing 一次 SQL + 结果一致 |
| F13 | PASS | Rust profile/incremental/asset_tree 走 source；内容校验保留 |
| F14 | PASS | Node 资产迁移测试 |
| F15 | PASS | Python 资产迁移测试 |
| F16 | PASS | Swift 资产迁移 + Go 全局缓存 source + Go 探针隔离 |
| F17 | PASS | 全部 13 条 Smart 规则迁移 + 规则测试 |
| F18 | PASS | 单模块命令先 prepare 共享 Inventory；E2E 单模块入口测试 |
| F19 | PASS | 生产命令不再走旧独立基础扫描；旧函数保留测试/历史 |
| F20 | PASS | 五模块共享同一 generation 输入并校验 |
| F21 | PASS | 0 字节/小 Manifest 测试与真实文件覆盖 |
| F22 | PASS | Snapshot 阈值独立于业务完整 Inventory |
| F23 | PASS | partial/truncated 处理；partial 阻断资产/记录 incomplete |
| F24 | PASS | 排除规则索引与 Developer/Smart 测试 |
| F25 | PASS | E2E watcher 更新后缓存失效、模块重派 |
| F26 | PASS | dev/smart/disk/large/dupes scope 绑定 |
| F27 | PASS | 多模块归属/共享快照测试 |
| F28 | PASS | Git tracked 回归（cleanup 全量） |
| F29 | PASS | Cargo 多锁回归 |
| F30 | PASS | 安全链回归（cleanup 229） |
| F31 | PARTIAL | 夹具旧/新结果一致；真实 HOME/磁盘未与旧实现逐项 diff |
| F32 | PASS | 受保护候选无意外变为可清理（回归+E2E） |
| F33 | PASS | 既有取消/任务生命周期测试 + prepare 取消语义 |
| F34 | PASS | 读事务固定版本、发布校验；TOCTOU 见 F06 |
| F35 | PASS | access.rs 统计接入全路径 |
| F36 | PASS | 受控测试派生阶段目录枚举=0 |
| F37 | PASS | 实测倍率 1.0–1.1104 |
| F38 | PASS | derive 3 条查询/scope，无逐文件 SQL；indexQueries 记录 |
| F39 | PASS | 100k release 真实服务基准 |
| F40 | PASS | `~/Develop/app` 完整统一扫描 |
| F41 | PASS | 真实 HOME 完整统一扫描 |
| F42 | PASS | 真实内部磁盘完整统一扫描 |
| F43 | 实测 | 见性能表（HOME 88.7s / 磁盘 106.1s） |
| F44 | 实测 | 已有索引派生（dev 117ms skip；home 增量 145s） |
| F45 | 实测 | 100k 12ms / 开发 117ms skip；真实 HOME/磁盘受实时事件影响 |
| F46 | 实测 | 首有效结果 2.65s / 3.52s / 13.1s / 69.1s / 84.9s |
| F47 | 实测 | Cargo/Git/Other 分类统计 |
| F48 | 实测 | 峰值 RSS 61MiB–1.32GiB；索引 0.72MiB–1.52GB |
| F49 | PASS | cleanup 229 passed |
| F50 | PASS | index 56 passed |
| F51 | PASS | Tauri 7 passed |
| F52 | PASS | tsc + 1143 frontend passed |
| F53 | PASS | Windows cleanup cargo check |
| F54 | BLOCKED | Windows index cargo check（MSVC SDK 缺失） |
| F55 | BLOCKED | 无 Windows 真机/VM |
| F56 | PASS | 独立复审无 P0，2 P1 + 5 P2 记录 |
| F57 | PASS | P0/P1 全部修复并回归；P2 部分修复并记录 |
| F58 | PASS | 最终候选回归/真实扫描/证据一致 |
| F59 | PASS | 临时 worktree/进程/数据库/日志清理（见 cleanup-ledger.json） |
| F60 | PASS | 本地分支提交完成 |
| F61 | PASS | main 保持 `4fba70c` 未变 |
| F62 | PARTIAL | 五模块迁移/一致性/真实扫描完成；性能目标部分未达、Windows 真机/编译 BLOCKED、P2 残留 |
