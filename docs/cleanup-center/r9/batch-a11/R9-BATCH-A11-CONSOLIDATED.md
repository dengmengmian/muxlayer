# MuxLayer Cleanup Engine R9 — Batch A.1.1 交付报告（自包含 · 可直接转发评审）

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- 起始 HEAD：`b45bf4293e7f7e44f788a78eeb1c83e29204a51b`
- 参考 main：`4fba70c29c27c1b476a95e11fd196b1e4e165f02`（未修改）
- 日期：2026-12-31
- 性质：**Batch A.1.1 部分完成（PARTIAL）；SINGLE_PASS_SCANNING = FAIL**。Disk/Large/Dupes 已迁移到统一持久清单派生；Developer 与 Smart 尚未迁移。

---

## 1. 最终状态

```text
IMPLEMENTATION_STATUS = PARTIAL
UNIFIED_INVENTORY = PARTIAL（按 generation 读取的派生读取层已完成；未抽象统一 trait）
SINGLE_PASS_SCANNING = FAIL（Disk/Large/Dupes 单次；Dev/Smart 仍独立遍历）
DISK_MIGRATION = PASS（由 SQLite 索引派生 DiskScanSnapshot，0 目录枚举）
LARGE_MIGRATION = PASS（由派生共享快照派生候选，0 目录枚举）
DUPLICATE_CANDIDATE_MIGRATION = PASS（候选 0 目录枚举；内容确认保留）
DEVELOPER_DISCOVERY_MIGRATION = FAIL
DEVELOPER_SIZING_MIGRATION = FAIL
SMART_MIGRATION = FAIL
GENERATION_CONSISTENCY = PARTIAL
CACHE_INVALIDATION = PARTIAL（后台更新失效代码已实现；缺端到端测试）
SCAN_SCOPE_CONSISTENCY = PASS（dev roots + smart resolved scope 绑定）
RESULT_PARITY = PASS（Disk/Large/Dupes 自动化夹具；真实 HOME 未重新对照）
DATA_SAFETY = PASS（未削弱安全链；cleanup 测试全通过）
MACOS_NATIVE_VALIDATION = PARTIAL（自动化夹具；本轮未重跑真实只读扫描）
WINDOWS_ARCHITECTURE = PARTIAL（派生层共用平台无关索引；未交叉编译新代码）
WINDOWS_COMPILE = PARTIAL（muxlayer-cleanup 交叉 PASS；muxlayer-index BLOCKED）
WINDOWS_NATIVE_RUNTIME = BLOCKED
AUTOMATED_TESTS = PASS（cleanup 229 / index 49 / Tauri 5 / tsc + 前端 50）
INDEPENDENT_REVIEW = PASS（6 项 P1：5 修复 + 1 核实不成立；见 independent-review.md）
RESOURCE_CLEANUP = PASS
BATCH_A1_1_OVERALL = PARTIAL
READY_FOR_BATCH_A1_2 = PARTIAL（Dev/Smart 未迁移，核心目标未闭合）
LOCAL_MAIN_INTEGRATION = NOT_REQUESTED
PUSH = NOT_EXECUTED
TAG = NOT_EXECUTED
RELEASE = NOT_EXECUTED
```

---

## 2. 最重要的架构结论（逐问回答）

1. **用户点击一次扫描，物理磁盘实际遍历几次？** 当前统一协调器路径：索引原生枚举 1 次 + Developer discovery 1 次（WalkDir）+ Developer sizing 逐项目 inventory 遍历 + Smart 规则定向遍历。Disk/Large/Dupes 不再遍历。
2. **基础目录枚举倍率？** 未达 ≤1.2×。自动化证明 Disk/Large/Dupes 派生阶段目录枚举为 **0**；但 Dev/Smart 仍产生额外枚举，真实全链路倍率未在生产运行采集，结构性结论为 >1.2×。
3. **哪些模块仍独立递归？** Developer discovery（WalkDir）、Developer sizing（逐项目 inventory walk）、Smart 规则（read_dir + summarize_dir + WalkDir）、生态资产（Node/Python/Swift WalkDir / read_dir）。
4. **是否所有模块使用统一 Inventory？** 否。Disk/Large/Dupes 使用统一持久索引 generation；Dev/Smart 仍直接访问文件系统。
5. **Disk 如何产生目录统计？** `muxlayer_index::derive::derive_views` 从已发布 SQLite generation 读取 `index_directories` + `index_directory_entries` + `index_file_objects`，在内存构造 `DiskScanSnapshot`（节点树、硬链接全局去重、分类、包折叠、符号链接计数），`diskj::install_derived_disk_snapshot` 安装；全过程无 `read_dir`。
6. **Large 如何产生候选？** 由 derive 生成同一 generation 的共享 `ScanSnapshot`（`min_recorded_size_bytes = min(large阈值, dupes阈值, 256KiB)`），经 `start_large_scan_from_inventory` 强制复用该快照并调用既有 `scan_large_from_snapshot` 做保护/分类；快照不可用时返回 `INVENTORY_SNAPSHOT_UNAVAILABLE`，不再回扫磁盘。
7. **Dupes 如何产生候选？** 同一派生共享快照 + `scan_duplicates_from_snapshot`：尺寸分组/硬链接对象别名/克隆保守判断继承既有实现，内容确认仍对候选做真实抽样与完整 SHA-256 读取（允许的内容验证）。
8. **Developer 如何发现项目？** **未迁移**：仍 `scan.rs::discover_root` 使用 `WalkDir` 遍历 roots，按 marker 收集项目与 `.git` 仓库。
9. **Developer 如何计算项目大小？** **未迁移**：仍 `size_project` 对每个 seed 调用 `walk_inventory_with_sink`（`muxlayer-cleanup` 并行 inventory 遍历），保留硬链接去重与 build/deps/source 分类。
10. **Smart 如何完成规则匹配？** **未迁移**：仍由 `scan_smart_cancellable` 调用各规则 collector（`read_dir` 列目录、`summarize_dir_cancellable_fast` 统计、`WalkDir` 历史日志），保留原有保护/运行状态/默认选择策略。
11. **哪些文件系统访问仍然必须存在？** Manifest/配置读取、重复文件内容抽样与 SHA-256、执行前安全复核、Git/Cargo 只读子进程、工具版本探针、缓存目录统计；这些是内容确认/安全验证/外部探针，不是基础目录发现。
12. **为什么这些访问不能复用 Inventory？** Manifest 与内容验证需要最新真实内容（不能信任缓存元数据）；Git/Cargo 需要运行外部工具；执行前复核必须看执行时刻状态。但 Dev/Smart 的**基础目录发现与 sizing** 本应复用 Inventory，尚未实现，属于本批次未完成项。
13. **已有索引能否直接产生所有模块结果？** 否。Disk/Large/Dupes 可以（无变化或背景更新后重新派生）；Dev/Smart 仍会独立遍历。
14. **后台监听消费事件后业务缓存如何失效？** 索引 monitor 每次成功增量刷新后：`shared.bump_generation()`、`shared.clear_scan_snapshot()`、`manager.mark_dev_stale()`；内存模块缓存（disk/large/dupes/smart）generation 检查失效，dev stale 标记失效；下一次扫描跳过无变化复用路径并从新索引重新派生 Disk/Large/Dupes；前端 `cleanupIndexUpdated` 事件 400ms 防抖刷新 disk/large/dupes/scope 视图（R9-061）。
15. **如何防止不同 generation 结果混合？** 一次统一扫描先同步得到 `IndexSyncInfo.scopes`（各 scope active generation），随后 `derive_views` 一次读取同一批已发布 generation 并产出 disk + 共享快照；`DerivedViews.generations` 返回所读 generation 集合；Large/Dupes 共享该快照（`validate_snapshot` 校验 scope/roots/volumes/generation）；后台更新会使旧快照因 generation 变更失效。
16. **用户排除目录是否实际完全跳过？** 索引构建/增量/watcher 已在 Batch A.1 测试验证跳过；派生只读取排除后的索引。Dev/Smart 在 A.1 已注入排除规则但本轮未新增端到端断言。
17. **是否存在数据库逐文件查询？** 派生使用 3 条流式查询（目录、`.git` 父目录、条目+文件对象 join），无逐文件 SQL；查询次数/行数通过 `access::record_index_read` 记录。
18. **是否存在多份完整文件树？** Disk 派生只有一份 `DiskScanSnapshot`；共享快照只保留 ≥阈值文件；不再由 Disk 遍历产生快照。但 Dev/Smart 仍各自维护自身状态（未迁移）。
19. **是否保留全部安全验证？** 是：清理计划/执行前身份复核、保护策略、Git tracked、Cargo 多锁、克隆保守计量、隔离区逻辑全部未改；`muxlayer-cleanup` 229 项测试全通过；Large/Dupes 仍通过既有策略函数分类/保护，执行前复核未绕过。
20. **是否还有影响 A.1.2 的架构缺陷？** 是：Dev discovery/sizing 与 Smart 规则未消费统一清单；单模块旧命令仍可触发旧扫描；跨模块候选物理去重未完成；派生层尚未抽象统一 `InventoryReader` trait；真实生产协调器端到端基准未测量。

---

## 3. 本次实际改动

| 文件/模块 | 内容 |
|---|---|
| `crates/muxlayer-cleanup/src/access.rs`（新增） | 跨模块访问统计：11 类消费者 × 11 类访问、诊断模式唯一目录/重复枚举/基础倍率、进程分类、索引读取计数；生产默认仅原子计数 |
| `crates/muxlayer-cleanup/src/{inventory,scan,disk,rules,ecosystem,accounting,proc}.rs` | 接入消费者上下文与计数（inventory 原生/回退枚举、每条目元数据、补查；dev discovery WalkDir；disk walk；smart read_dir/summary；进程 spawn） |
| `crates/muxlayer-cleanup/src/{disk,snapshot}.rs` | 暴露 `categorize_derived` 与 `child_dir_flags` 供索引派生复用同一分类/目录 flag 规则 |
| `crates/muxlayer-index/src/derive.rs`（新增） | 从 SQLite generation 派生 `DiskScanSnapshot` + 共享 `ScanSnapshot`：目录树/父链/package 折叠/`.git` 传播/硬链接全局去重/分类/聚合/覆盖；流式 SQL 读取；取消支持 |
| `crates/muxlayer-index/src/lib.rs` | 导出 `derive` 模块 |
| `src-tauri/src/cleanup/diskj.rs` | `install_derived_disk_snapshot` 安装派生磁盘视图 |
| `src-tauri/src/cleanup/largej.rs`, `dupesj.rs` | `start_large_scan_from_inventory` / `start_dupes_scan_from_inventory`：仅允许消费共享快照，缺失时拒绝而不是回退独立扫描 |
| `src-tauri/src/cleanup/unified.rs` | 协调器在索引同步后立即 `derive_inventory_views`，安装 Disk + 共享快照；Disk 模块不再启动旧 `start_disk_scan`；Large/Dupes 走派生入口；后台增量刷新 bump generation/清快照/dev stale；metrics 增加 `diskDerivedFromIndex`、`filesystemAccess`；access 计数 reset/采集；dev/smart 缓存范围绑定 |
| `src-tauri/src/cleanup/manager.rs` | `dev_scan_reusable_for(resolved)` 按 roots 校验缓存复用 |
| `src-tauri/src/cleanup/smart_api.rs` | `SmartCache.scope_fingerprint` 记录解析范围，供复用校验 |
| `src/pages/cleanup/CleanupLayout.tsx` | 订阅 `events.cleanupIndexUpdated`，400ms 防抖刷新派生视图 |
| `src/lib/cleanupUnifiedApi.ts` | 类型新增 `diskDerivedFromIndex`/`filesystemAccess`/`entriesObserved` |
| `crates/muxlayer-index/src/bin/index_bench.rs` | 崩溃子进程退出码断言 `Some(99)`（R9-064） |
| 测试 | `crates/muxlayer-index/tests/derive_test.rs`（2）、`crates/muxlayer-cleanup/tests/access_metrics_test.rs`（1） |

---

## 4. 文件系统访问对照（自动化实测 + 基线说明）

| 指标 | Batch A.1（基线，代码/文档） | Batch A.1.1（自动化夹具实测） | 改善 |
|---|---:|---:|---:|
| 唯一目录数量（fixture） | 4（root+3 子目录） | 4 | — |
| Disk 派生目录枚举 | 1 次完整遍历（~4 目录） | **0** | 消除 |
| Large 候选目录枚举 | 0（复用 disk 快照） | **0** | 保持 |
| Dupes 候选目录枚举 | 0（复用 disk 快照） | **0** | 保持 |
| 派生阶段总目录枚举 | ≥1（disk 全量） | **0**（`derive_test` 断言） | 消除 disk 重扫 |
| 索引读取（派生） | 0（走文件系统） | 3 条流式 SQL / 每 scope（记录于 access） | 新增可控 DB 读取 |
| 元数据读取 | disk 遍历每条目 lstat | 派生 0（读索引行）；inventory 仍逐条记录 | 减少 |
| 内容读取/哈希 | 重复文件确认 | 保留（候选确认） | 不变 |
| 外部子进程 | 555（HOME dev） | 未变（dev 未迁移） | 未改善 |
| 真实 DEV/Smart 目录枚举 | 仍存在 | 仍存在 | 未改善 |
| 基础扫描倍率 | >2×（Disk+Dev+Smart） | Disk 0 + Dev/Smart 仍有 → 未达 ≤1.2× | 部分改善 |

基线真实指标（Batch A.1）：HOME 索引 46.19s / 整盘 85.85s / HOME dev 49.31s / 子进程 555；本轮未重新采集真实生产协调器指标（记为 NOT_EXECUTED，不编造数值）。

---

## 5. 性能对照

| 场景 | Batch A.1 | Batch A.1.1 | 目标 | 状态 |
|---|---:|---:|---:|---|
| 真实开发目录 | 49.31s | 未重新测量（代码路径未变） | — | NOT_EXECUTED |
| HOME 基础枚举 | 46.19s（索引） | 未变 | ≤35s | NOT_EXECUTED（沿用基线） |
| HOME 开发扫描 | 49.31s | 未变 | ≤15s | FAIL（未迁移） |
| 整盘索引构建 | 85.85s | 未变 | ≤60s | NOT_EXECUTED（沿用基线） |
| 整盘统一扫描端到端 | 未测 | 未测（需 Tauri 运行时） | ≤60s | NOT_EXECUTED |
| 已有索引业务结果恢复 | 未测 | 派生在夹具级验证 | — | NOT_EXECUTED |
| 无变化重新扫描 | 未测 | 未测 | ≤3s | NOT_EXECUTED |
| 修改单文件后更新 | 未测 | 未测 | ≤5s | NOT_EXECUTED |
| 首批有效结果 | 未测 | 未测 | ≤3s | NOT_EXECUTED |
| 取消响应 | 未测 | derive 支持取消（测试未计时） | ≤200ms | NOT_EXECUTED |

已证明的架构指标：Disk/Large/Dupes 派生阶段目录枚举 **0**；派生读取为流式 SQL（无逐文件查询）。

---

## 6. 功能一致性（自动化夹具 `derive_test.rs`）

| 项 | 直接索引参考 | 派生结果 |
|---|---:|---:|
| 文件条目（含硬链接别名） | 5 | 5（快照记录 5；Disk 物理对象去重后 4） |
| 目录 | 4（root+3） | 4（快照 dirs=4；Disk nodes=4） |
| 符号链接 | 1 | 1 |
| 硬链接 | 2 路径 1 对象 | Disk 只计 1 次；Dupes 作为别名不计独立副本 |
| Large（min=4096） | — | 1 个（`c/large.bin`） |
| Dupes（min=1） | — | 1 组 2 对象副本，硬链接为别名 |
| 快照复用校验 | — | `validate_snapshot` 通过 |
| 阈值 2048 快照 | — | 仅 `large.bin`；Disk 总数仍 4 |

真实 HOME/整盘的新旧候选数量对照未执行（本轮无真实协调器运行时），不得据此宣称真实环境零遗漏。

---

## 7. 自动化验证

| 套件 | 结果 |
|---|---|
| muxlayer-cleanup 全量 | **229 passed / 0 failed**（含新增 access_metrics_test） |
| muxlayer-index 全量 | **49 passed / 0 failed**（lib 4 + incremental 24 + index 18 + derive 3） |
| Tauri `cleanup_r9_unified_test` | **5 passed / 0 failed** |
| Frontend `tsc --noEmit` | PASS |
| Frontend 相关测试 | 9 files / **50 passed**（store/scan/pages/components；未跑全量 82 文件） |
| Windows cleanup 交叉 check | PASS（0 error，既有 warning） |
| Windows index 交叉 check | BLOCKED（bundled SQLite cc-rs 缺 MSVC `stdlib.h`；未运行本轮） |
| Windows 真机 | BLOCKED |
| cargo fmt --check | FAIL（仓库历史遗留，未做无关格式化） |

---

## 7.1 独立复审

独立子代理确认 6 项 P1（无 P0），全部处理：
1. derive 目录归属线性查找 O(N²) → 重写为 HashMap/按序向量 O(1)；
2. 嵌套 package / 系统元数据子树孤儿节点与语义 → 单遍 hidden/package owner 计算，整棵子树跳过/归外层 package；
3. 派生快照误记录 package/系统元数据子树 → 快照仅记录非 package、非系统元数据目录；
4. derive 失败/截断未失效旧缓存与共享快照 → 派生前 bump generation + clear shared snapshot；
5. derive SQL `NOT INDEXED` 与目录表重复读取 → 单次目录查询、去掉 `NOT INDEXED`；
6. 0MB 阈值疑问 → 核实 floor=`min(...)` 含 0 已兼容（min=0 测试通过）。
新增 package/system-metadata 回归测试；muxlayer-index 49 passed。详见 `independent-review.md`。

## 8. 安全与数据

- 真实用户目录本轮未被写入/删除/移动；测试全部使用 TempDir；未安装工具链、未改系统设置。
- 未削弱安全机制：清理计划/执行前复核、保护策略、Git tracked、Cargo 多锁、硬链接/克隆保守计量、隔离区逻辑保持原样；`muxlayer-cleanup` 229 tests 通过。
- 派生视图仅用于展示/候选，不构成清理授权；Large/Dupes 形成计划仍走原 `create_file_plan` 与执行前校验。
- 真实数据只读要求未违反；未触发云端下载。

---

## 9. 遗留与后续（A.1.2/A.1.3）

1. **Developer discovery/sizing 迁移**：按 marker 查询索引 + 目录聚合/递归索引查询，消除 WalkDir 与逐项目 inventory walk；保留 Cargo/Git 安全边界与生态资产能力。
2. **Smart 规则迁移**：规则改为消费索引目录摘要与条目查询，保留全部运行状态/保护/默认选择策略与内容确认。
3. **单模块入口统一**：旧 disk/large/dupes/dev/smart 命令在索引可用时走派生/统一服务，索引不可用时给出明确状态而不是静默独立全扫。
4. **真实生产端到端基准**：以统一协调器在生产服务层跑静态夹具 / 100k / 开发目录 / HOME / 整盘，记录访问统计与阶段耗时；完整 GUI 验收留 A.1.4。
5. **持久化 ResultVersion**（A.2）：业务结果绑定 `inventory_generation + configuration/protection_revision + algorithm_revision`。
6. **R9-063** 5M 崩溃恢复测试场景扩展留 A.1.3。

## 10. Git 状态

- Repository: `dengmengmian/AgentGate`；Branch: `cleanup-engine-r9`
- Initial HEAD: `b45bf4293e7f7e44f788a78eeb1c83e29204a51b`
- Main Before/After: `4fba70c29c27c1b476a95e11fd196b1e4e165f02` / 未变
- Final HEAD/Tree/Commits：见提交后最终记录（`cleanup-ledger.json` 与最终交付回复）
- Temporary Worktrees: 无；Remaining Resources: 无
- Push/Tag/Release：未执行
