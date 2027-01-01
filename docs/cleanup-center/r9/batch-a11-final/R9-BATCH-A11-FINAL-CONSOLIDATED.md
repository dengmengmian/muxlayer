# MuxLayer Cleanup Engine R9 — Batch A.1.1 Final 交付报告（自包含 · 可直接转发评审）

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- 起始 HEAD：`e507c7655a16c5eb2ad47f171db9000ffc2d0ed8`
- 参考 main：`4fba70c29c27c1b476a95e11fd196b1e4e165f02`（未修改）
- 代码候选：`fa72b0536d89691f56e46bab7fb5e4b4fbef0813`（tree `b086833623a8f21139bc4ac7162e60f2f7c470a5`）
- 日期：2027-01-01
- 性质：**核心架构迁移完成（五模块共享统一 Inventory），但性能目标部分未达、Windows 真机/Index 交叉编译 BLOCKED、部分 P2 残留；Overall = PARTIAL**。

---

## 1. 最终状态

```text
IMPLEMENTATION_STATUS = COMPLETE_WITH_KNOWN_LIMITS
SHARED_INVENTORY = PASS（统一 InventorySource 契约 + SQLite 固定版本读事务）
SINGLE_PASS_SCANNING = PASS（基础目录枚举仅 Inventory；Disk/Large/Dupes/Developer/Smart 实测 0 枚举）

DISK_MIGRATION = PASS
LARGE_MIGRATION = PASS
DUPES_MIGRATION = PASS
DEVELOPER_DISCOVERY_MIGRATION = PASS
DEVELOPER_SIZING_MIGRATION = PASS
ECOSYSTEM_ASSET_MIGRATION = PASS（Node/Python/Swift/Rust/全局缓存；内容/安全复核保留）
SMART_MIGRATION = PASS（全部 13 条规则）

ALL_PRODUCTION_ENTRIES_UNIFIED = PASS（dev/smart/disk/large/dupes 命令统一先准备共享 Inventory）
FILE_IDENTITY_LOSSLESS = PASS
WINDOWS_128BIT_IDENTITY = PASS（公共层测试；Windows 真机 BLOCKED）
INVENTORY_READ_CONSISTENCY = PASS
RESULT_PUBLISH_CONSISTENCY = PARTIAL（InventoryVersion 校验 + prepare CAS；协调器校验→安装非同一互斥段）
CROSS_SCOPE_DEDUPLICATION = PASS
CACHE_INVALIDATION = PASS（watcher/refresh/reset + E2E）

REAL_HOME_SCAN = PASS（已执行，88.68s，partial coverage due 3 permission denied）
REAL_INTERNAL_DISK_SCAN = PASS（已执行，106.06s，partial due 289 permission denied）
PRODUCTION_COORDINATOR_BENCHMARK = PASS（五个 release ignored benchmark 全部执行）
FILESYSTEM_ACCESS_VALIDATION = PASS（倍率 1.0–1.1104，均 ≤1.2）

DATA_SAFETY = PASS（真实用户目录只读；清理/隔离/测试均在临时目录；安全回归 229 passed）
AUTOMATED_TESTS = PASS（cleanup 229 / index 56 / Tauri 7 / frontend 1143）
INDEPENDENT_REVIEW = PASS（无 P0；2 P1 已修复；5 P2 部分修复并记录）
WINDOWS_COMPILE = PARTIAL（muxlayer-cleanup PASS；muxlayer-index BLOCKED）
WINDOWS_NATIVE_RUNTIME = BLOCKED
TEMPORARY_RESOURCE_CLEANUP = PASS

BATCH_A1_1_FINAL_OVERALL = PARTIAL
READY_FOR_BATCH_A1_2 = YES_WITH_KNOWN_LIMITS

LOCAL_MAIN_INTEGRATION = NOT_REQUESTED
PUSH = NOT_EXECUTED
TAG = NOT_EXECUTED
RELEASE = NOT_EXECUTED
```

---

## 2. 五模块最终迁移矩阵

| 模块 | 修改前数据来源 | 修改后数据来源 | 独立基础枚举 | 结果版本 | 正确性 |
|---|---|---|---:|---|---|
| Disk | 文件系统遍历 / 旧 Disk snapshot | `derive_views` 从 SQLite 活跃 generation 派生 `DiskScanSnapshot`，`install_derived_disk_snapshot` 安装 | **0** | 绑定 `InventoryVersion`，`disk_state` 校验 | PASS |
| Large | Disk 共享快照，可回退独立扫描 | `start_large_scan_from_inventory` 仅消费派生共享快照；缺失返回 `INVENTORY_SNAPSHOT_UNAVAILABLE` | **0** | 共享快照携带 `InventoryVersion`，复用前校验 | PASS |
| Dupes | Disk 共享快照 + 内容确认 | 同一派生共享快照 + 既有抽样/SHA-256 确认 | **0** | 同上 | PASS |
| Developer | `WalkDir` discovery + 逐项目 `walk_inventory_with_sink` + ecosystem `WalkDir/read_dir/tree_snapshot` | `IndexInventorySource.find_markers` + 一次 SQL `size_projects` + ecosystem/rustmod `InventorySource`；Cargo/Git 必要探针保留 | **0** | 扫描前固定 source version，发布前持久化版本校验 | PASS |
| Smart | 各规则独立 `read_dir/WalkDir/summarize_dir/tree_snapshot` | `scan_smart_with_source`：13 条规则全部基于 `list_dir/summary/files_below/find_markers/asset_tree`；trash info 同样走 source | **0** | generation + scope_fingerprint + 发布前版本校验 | PASS |

---

## 3. 必须直接回答的关键问题

1. **用户点击一次全盘扫描，实际执行几次基础磁盘遍历？** 1 次（持久索引原生枚举）。Disk/Large/Dupes/Developer/Smart 派生阶段基础目录枚举均为 0；受控测试与真实 `consumerDirectoryVisits` 均验证。
2. **五个业务模块是否全部消费统一 Inventory？** 是。Disk/Large/Dupes 消费同一 SQLite generation 派生视图；Developer/Smart/Ecosystem 通过 `IndexInventorySource` 的固定读事务消费同一索引。
3. **Developer 是否彻底移除独立 WalkDir 项目发现？** 是。项目标记由索引 marker 查询（kind 0/1、剪枝依赖/构建/VCS 目录、`CROSS JOIN` 强制索引计划），无 WalkDir。
4. **Developer 是否彻底移除逐项目完整 sizing？** 是。一次 scope 线性遍历 + 项目归属/相对路径分类，无逐项目文件系统 walk；`entries_sized=0`（source sizing 方式）。
5. **Node、Python、Swift 是否仍存在独立完整遍历？** 生产路径不再。资产目录/摘要/树快照由 `InventorySource`（`summary`/`list_dir`/`find_markers`/`asset_tree`）提供；保留 Manifest/文本内容读取、Git/Cargo 探针与执行前安全复核（明确允许）。
6. **Smart 所有已有规则是否完成迁移？** 是。app_cache、cache_generic、app_logs、crash_reports、temp files/dirs、5 个浏览器规则、installers、leftovers 全部走 source；保护/运行状态/默认勾选回归通过。
7. **单独点击某个模块的扫描按钮是否仍可能绕过统一服务？** 否（生产 Tauri 命令）。`cleanup_scan_start`、`cleanup_smart_scan_start`、`cleanup_disk_scan_start`、`cleanup_large_scan_start`、`cleanup_dupes_scan_start` 均先调用 `prepare_shared_inventory`；无索引时 `INVENTORY_NOT_READY`，不再静默 FS 回退。旧 job 函数仅保留测试/历史参考。
8. **当前基础目录枚举倍率？** 实测：Dataset A 1.0，100k 1.0，真实开发目录 1.0001，真实 HOME 1.0039，真实内部磁盘 1.1104（首次）/1.0（二次），全部 ≤1.2。
9. **哪些额外文件系统读取仍然存在？** Manifest/`.env`/锁文件等必要内容读取；重复文件抽样与 SHA-256；索引派生 TreeSnapshot 对应的执行前 live tree 复核；Cargo metadata/版本、Git 仓库/worktree/status/tracked 探针；少量工具版本探针；Rust 增量单元 `unit_snapshot` 内容校验；Smart/leftovers 的 plist/配置文件读取。
10. **为什么这些读取不可通过 Inventory 复用？** 内容确认和安全验证必须反映执行时刻真实状态；Git/Cargo 需要外部工具语义；清单不保存文件内容/凭据；不能以缓存元数据代替安全复核。
11. **Windows 128-bit 文件身份是否完整保留？** 是。`identity_hi/identity_lo` 无损读入 derive/inventory source；`FileIdentity/ScanIdentity/SnapDir/SnapFile/LargeFile` 带 `ino_hi`；symlink 元数据也创建 kind=2 索引对象；公共层边界测试通过。
12. **是否还存在有符号转换归零问题？** 否。去掉 `.max(0) as u64`，SQLite INTEGER 按位 `as i64`/`as u64` 往返；`0x8000...`/`0xFFFF...` 测试通过。
13. **如何保证目录与文件记录来自同一读取版本？** `derive_views` 在单个 `BEGIN DEFERRED` 事务读取全部表；`IndexInventorySource` 构造即开启并持有固定读事务；测试证明 writer 发布新 generation 后旧 source 不可见新文件。
14. **如何防止派生期间索引更新导致旧结果覆盖？** 记录实际 `InventoryVersion`；发布前校验 shared generation 与 persisted active_generation/storage_key/volume/root；`prepare` 使用 prospective generation + CAS；失败/取消保留旧快照；DiskCache/SharedSnapshot 保存版本并复验。残留：协调器校验→安装非同一互斥段。
15. **后台 watcher 消费事件后如何保证业务缓存有效？** monitor 成功增量刷新后 bump generation、清共享快照、`mark_dev_stale`；explicit refresh/reset 同样失效；E2E 验证更新后必须重新派生。
16. **是否存在跨范围物理空间重复计算？** 硬链接按 `(volume_id, hi, lo)` 全局去重，多范围保留路径但物理字节/计数一次；不同卷相同 ID 不合并；未知身份不合并。跨模块候选合并留 A.1.2。
17. **是否存在隐藏 SQL 全表重复扫描？** 派生每 scope 3 条流式查询；Developer sizing 每 scope 一次 entries 线性遍历；marker 查询按 scope/root 子树并剪枝；修复了递归 CTE 被选为坏计划导致的 141s O(N²) 问题。仍存在 `size_projects` 整 scope 加载（一次），非逐项目全表。
18. **真实 HOME 完整统一扫描用了多久？** 首次全量 88.68s（索引 61.17s，派生 Disk 5.08s，首有效结果 69.10s，dev 19.48s，large 0.28s，dupes 0.80s，smart 1.11s）；二次真实事件增量 145.32s。
19. **真实内部磁盘完整统一扫描用了多久？** 首次 106.06s（索引 77.56s，Disk 4.69s，首有效结果 84.87s，dev 21.07s，dupes 5.13s，smart 0.95s）；二次增量 41.57s。
20. **首批真实有效结果用了多久？** 实测：Dataset A 2.65s；100k 3.52s；开发目录 13.14s；HOME 69.10s；内部磁盘 84.87s（均为 coordinator 返回 Disk 有效结果时刻）。
21. **已有索引后的再次扫描用了多久？** 无变化夹具：100k 12ms、开发目录 117ms（全部模块 skipped）；真实 HOME/磁盘因实时文件事件执行增量并重派，分别 145.32s / 41.57s。
22. **外部子进程还剩多少？** 571（开发目录）/643（HOME）/644（磁盘）/45–46（夹具）：约 64–75 Cargo、481 Git、86–88 其他。目标 <200 **未达**。
23. **当前最大性能瓶颈是什么？** 首次全量身份/大小/metadata 枚举（HOME 61s、磁盘 77s 索引阶段）与数百项目的 Git/Cargo 探针（额外 571–644 进程，dev 模块 ~10–21s）；索引写入/WAL（HOME 193MiB、磁盘 250MiB）与旧 generation 清理。
24. **后续 A.1.2 可直接复用哪些能力？** `InventorySource` 契约、固定版本读事务、`InventoryVersion` 校验、SQLite 派生、跨 scope 身份/硬链接键、Smart 规则源适配、空变化缓存 fast path、访问统计与基准 harness。
25. **是否仍存在阻塞下一阶段的架构问题？** 无阻塞架构缺陷；残留为性能目标（子进程/全量时延）、协调器发布临界区 TOCTOU（P2）、protection/config revision 未填充、Windows 真机与 index 交叉编译阻塞、跨模块候选物理合并留 A.1.2。

---

## 4. 真实扫描性能对照（release 实测）

环境：macOS arm64 Darwin 25.6.0，8 CPU，16 GiB RAM，内部 APFS；索引与 appdata 全在临时目录；真实用户目录只读；开启 access 诊断模式。

| 指标 | 原始基线 / 上轮参考 | 本轮实测 | 目标 | 状态 |
|---|---:|---:|---:|---|
| HOME 开发扫描（完整协调器） | 49.31s（A.1） | 23.09s（`~/Develop/app`）；HOME 88.68s | 实测/≤15s 分析 | dev 模块 9.88s（开发目录）；HOME dev 19.48s 未达 ≤15s |
| HOME 索引构建 | 46.19s（A.1） | 61.17s（2.47M 文件） | ≤35s | FAIL |
| 内部磁盘完整扫描 | 85.85s 索引（A.1） | 106.06s（3.43M 文件） | ≤60s | FAIL |
| 100k 完整统一扫描 | — | 4.26s（索引 0.68s，派生 0.07s） | 实测 | 已测 |
| 无变化重新扫描 | 不支持 | 12ms（100k）/117ms（开发目录） | ≤3s | PASS（夹具） |
| 首批有效结果 | 9.33s（原始） | 2.65s / 3.52s / 13.14s / 69.10s / 84.87s | ≤3s | 仅夹具 PASS；真实 FAIL |
| 已有索引业务派生 | 不支持 | 100k 无变化 12ms；HOME 增量 145s | 实测 | 已测 |
| 基础目录枚举倍率 | 未测 | 1.0–1.1104 | ≤1.2 | PASS |
| 外部子进程 | 1175（原始）/555（A.1） | 571 / 643 / 644 | <200 | FAIL |
| 峰值 RSS | — | 61MiB–1.18GiB（诊断开启） | 实测 | 已测 |

完整原始脱敏数据见 `evidence/benchmark-summary.json`。

### 文件系统访问分模块（真实首次全量）

| 模块 | 基础目录枚举 | 元数据访问 | 内容读取/哈希 | 安全复核 | 子进程 |
|---|---:|---:|---:|---:|---:|
| Inventory | 65,425（开发）/379,164（HOME）/815,788（磁盘） | 811k / 2.91M / — | 0 | 0 | probe 共用 |
| Disk | 0 | 0 | 0 | 0 | 0 |
| Large | 0 | 0 | 0（快照候选） | 0 | 0 |
| Dupes | 0 | 0 | 0（候选阶段；内容确认在派生后） | 0 | 0 |
| Developer | **0** | 0 | 0（索引读取归 IndexRead） | 0 | 571（Cargo/Git/Other） |
| Smart | **0** | 0 | 0（索引） | 0 | 0 |
| Ecosystem | **0**（通过 IndexRead） | 0 | 0（索引） | 0 | 0 |

注：内容 SHA-256/安全复核发生在后续计划/执行阶段，不计入扫描派生枚举；真实扫描结果中 `consumerDirectoryVisits` disk/large/dupes/developer/smart 全为 0。

---

## 5. 本轮新增缺陷修复（R9-068～074 与新增 R9-075～085）

| ID | 问题 | 修复 | 回归 |
|---|---|---|---|
| R9-068 | 派生分多次读取、无一致性事务 | derive/IndexInventorySource 固定 deferred read transaction；writer 发布新 generation 测试 | `inventory_source_reads_one_fixed_generation...` |
| R9-069 | Windows 128-bit 身份截断 | `ino_hi` 全链路；symlink kind=2 对象；Snap/Large/FileIdentity | 高位身份测试 |
| R9-070 | 有符号转换归零 | 按位往返，去掉 `.max(0) as u64` | `0x8000...`/`0xFFFF...` |
| R9-071 | 派生使用错误 generation 发布 | 捕获 `InventoryVersion`、发布校验、prepare CAS | derive/generation 测试 |
| R9-072 | 跨 scope 硬链接重复 | 全局 `(volume_id, hi, lo)` key，多路径保留 | 多 scope 测试 |
| R9-073 | 单模块命令绕过统一扫描 | 五命令先 `prepare_shared_inventory`；无索引拒绝 | E2E 单模块入口测试 |
| R9-074 | 实际 Index generations 未校验 | `verify_inventory_version` + DiskCache/SharedSnapshot 版本 | 版本失效/复用测试 |
| R9-075 | 索引 TreeSnapshot 删除校验必失败 | 非 file 条目对齐 kind/dev/ino/mtime；索引 symlink 元数据；`delete_tree` 测试 | inventory_source_test |
| R9-076 | Smart/全局缓存/orphan 静默丢规则 | 区分 out_of_scope/not_found/partial；绑定全部活跃 scope；warnings | Smart 旧/新一致测试 |
| R9-077 | Go 探针写用户 HOME telemetry | 隔离临时 HOME + 显式缓存路径 | 真实基准无该事件 |
| R9-078 | partial coverage 未传递 | IndexInventorySource partial 标记，summary/asset_tree/sizing 保守处理 | partial 逻辑；真实 HOME/磁盘 partial |
| R9-079 | 递归 CTE 坏计划导致 discovery 141s | `CROSS JOIN` 强制 `(scope,parent_id)` 覆盖索引 | 真实开发目录 discovery 72ms |
| R9-080 | refresh 取消清旧快照/错误码错 | derive 后 CAS 提交；失败保留旧快照；统一错误码 | 手工/测试路径 |
| R9-081 | DiskCache 无版本校验 | DiskCache 保存 version，disk_state 复验标 stale；prepare 窗口缩小 | 代码/基准 |
| R9-082 | Marker 类型误判 / rustmod not_in_inventory | kind 0/1、scan 过滤目录 marker；仅 not_found 视为未构建 | 索引/scan 测试 |
| R9-083 | Temp 目录 mtime 误用聚合时间 | entry mtime 用目录自身，summary 用最新内容 | temp 规则测试 |
| R9-084 | Apps leftover 直接 FS 枚举 | 索引存在时使用 `scan_leftovers_with_source` | cleanup 回归 |
| R9-085 | 无索引静默 FS 回退 | manager 返回 `INVENTORY_NOT_READY`；启动预检/失败状态 | E2E / 测试 |

独立复审见 `issue-and-review-register.md`：无 P0，2 个 P1 已修，5 个 P2 部分修复并记录。

---

## 6. 自动化/工程验证

- `muxlayer-cleanup`: **229 passed / 0 failed / 0 skipped**
- `muxlayer-index`: **56 passed / 0 failed / 0 skipped**（lib 4 + derive 5 + incremental 24 + index 18 + inventory_source 5）
- Tauri: **7 passed / 0 failed**（unified 5 + final E2E 2）
- Frontend: `tsc --noEmit` PASS；vitest **82 files / 1143 passed**
- Windows cleanup 交叉：**PASS**；Windows index 交叉：**BLOCKED**（MSVC stdlib.h）；Windows 真机：**BLOCKED**
- `git diff --check`：PASS；`cargo clippy`：0 error（既有/新增 style warnings）；`cargo fmt --all -- --check`：受既有历史差异影响 FAIL（未做无关全仓格式化）
- 真实基准 5 个 ignored release tests 全部执行（原始日志已删除，脱敏证据在 `evidence/`）。

---

## 7. 资源与 Git

- 所有破坏性/多生态测试仅在 TempDir；真实 HOME、开发目录、内部磁盘只读；真实索引写入临时 appdata 并已随 TempDir 删除。
- 临时日志 `/tmp/a11-final-*.log`、profiling DB `/tmp/a11-prof.sqlite*` 已删除；临时 Go probe 目录已清理；无临时 worktree/残留进程。
- Code Candidate：`fa72b0536d89691f56e46bab7fb5e4b4fbef0813`（tree `b086833623a8f21139bc4ac7162e60f2f7c470a5`）。
- Final HEAD / Final Tree / Main before-after / Local commits 记录在 `evidence/cleanup-ledger.json` 与最终交付回复。
- **未修改 main（`4fba70c`）；未 push、未 tag、未 release；未创建分支。**
