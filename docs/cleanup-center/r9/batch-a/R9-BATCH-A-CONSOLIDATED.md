# MuxLayer Cleanup Engine R9 — Batch A 交付报告（自包含 · 可直接转发评审）

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（起点 `c2cbcbc`；未合入 main、未 push、未 tag、未 release）
- 日期：2026-12-31
- 性质：**Batch A 部分完成（PARTIAL）**。本报告严格区分“生产实现完成 / 自动化与真实运行验证 / 编译验证 / 尚未完成”。

---

## 1. 结论先行

1. **扫描引擎已实装并接入正式生产路径**：macOS `getattrlistbulk`（含克隆/ctime/返回位图校验/精确补查）、有界并行 + 可取消（取消不再退回串行）、SQLite WAL 持久索引、真实 FSEvents 增量、后端统一 Scan Coordinator、前端五阶段串行已移除（改为单次后端请求 + 小状态轮询）。
2. **三项真实性能改善（同范围实测）**：
   - 带取消目录统计 `~/Develop/app`：串行 15.657 s → 并行 4.590 s（3.4×），文件数 633,776、allocated 106,773,217,280 B 完全一致。
   - HOME 开发扫描：审计基线 60.7 s → **39.91 s**；`cargo metadata` 探测 638 → **49**（Workspace 根优先 + 成员复用）；外部子进程 1,175 → **555**；峰值 RSS 200 MB。
   - 原生索引扫描：HOME 2.44M 目录项/376k 目录 73.3 s（1.05 GB 索引，首页摘要 0.09 ms，Top100 41 ms）；整盘 `/` 3.40M 目录项/721k 目录 147.7 s（1.55 GB 索引，RSS 208 MB）。
3. **空间统计关键缺陷修复**：APFS Clone 删除不再虚报释放（真实 `clonefile` 夹具：报告 freed=0、shared>0，原文件保持可读；实测卷可用空间无 4 MiB 级释放）；硬链接内部/外部区分；稀疏文件按分配块；部分共享克隆计入 unknown 且不贡献可回收估算。
4. **仍有关键缺口（不得宣称 Batch A 完成）**：
   - **真实 Desktop 验收 D01–D30 未执行**（Tauri 编译/绑定/共享层集成测试通过，但未启动 GUI 交互与截图）。
   - **未做到“一次发现多模块复用”**：index 已落盘并被 coordinator/查询命令使用，但 large/dupes 仍复用 disk 的旧共享快照，dev/smart 仍各自扫描；整盘存在 index/disk/dev/smart 多遍遍历。
   - 性能硬目标未达：HOME dev 39.9s（目标 ≤15s 争取 / >20s 深入优化）、整盘 147.7s（目标 45–60s）、子进程 555（目标 <200）。
   - 扫描范围/覆盖率治理（R9-009/023/030）、跨模块候选去重、统一 Accounting 业务口径（eligible/recommended）、完整 15 项释放实验矩阵未完成。
   - Windows：正式代码与交叉编译完成；**真机运行时 BLOCKED**；Windows coordinator 事件接线与 Windows 索引构建未真实验证。

---

## 2. 变更清单（按模块）

| 模块 | 文件 | 内容 |
|---|---|---|
| 核心 Inventory | `crates/muxlayer-cleanup/src/inventory.rs`, `inventory/macos.rs`, `inventory/windows.rs` | 原生批量枚举；返回位图解析 + 精确补查；clone/ctime/128-bit 身份/allocated_known/nlink_known；目录身份去重（firmlink/bind alias 不重复下降）；`walk_inventory_polled` 带取消并行；`scan_directory_native` 单目录 API；Windows FileIdExtd/Both + USN + ReadDirectoryChangesW |
| Accounting | `crates/muxlayer-cleanup/src/accounting.rs`、`fileops/fileops_unix.rs` | 统一 `AccountingSummary`（allocated/attributed/shared/unknown/reclaimable/confidence/observed delta）；克隆/硬链接/稀疏；purge/tree delete 克隆保守释放；A0 取消并行回归修复 |
| 开发扫描 | `crates/muxlayer-cleanup/src/scan.rs`, `rustmod.rs` | 项目 sizing 走可取消并行 inventory，共享全局并发预算；Workspace 根优先 cargo metadata，成员复用（含 member_manifests） |
| 持久索引 | `crates/muxlayer-index/` | SQLite schema/migration/reset/corruption recovery；流式 full build 单事务原子发布；增量 diff（移动/改名/硬链接/克隆/权限）；FSEvents watcher + 有界折叠 EventQueue + 丢失连续性；查询/分页/Top/身份查询；benchmark 工具 |
| Tauri | `src-tauri/src/cleanup/unified.rs`, `commands.rs`, `shared.rs`, `events.rs`, `lib.rs` | 后端统一扫描协调器（single-flight、取消、模块阶段状态、index sync + 现有模块任务）；索引 IPC（status/summary/children/files/top/lookup/refresh/reset）；FSEvents 监控线程 + `CleanupIndexUpdated` |
| 前端 | `src/store/cleanupScan.ts`, `src/lib/cleanupUnifiedApi.ts` | 删除五阶段串行编排，改为单次 unified start + 小状态轮询 + 统一取消；过期 token 防覆盖；新增 store 测试 |
| 文档/资产 | `docs/cleanup-center/r9/batch-a/*` | 本报告、路径矩阵、20 场景、SQLite 基准、计量、Windows、门禁、清理台账 |

---

## 3. 生产扫描路径（修改前后）

- 修改前（c2cbcbc）：前端 `cleanupScan.ts` 顺序 `diskStart → 轮询 → largeStart → 轮询 → dupesStart → 轮询 → devStart → 轮询 → smartStart → 轮询`；带取消的 `summarize_dir_cancellable_fast(Some(cb))` 走 `walk_inventory_serial`。
- 修改后：`cleanupScan.ts → cleanup_unified_scan_start` 单次请求；Rust `unified::run_coordinator`：
  1. `sync_index_for_scope`（inventory 并行枚举 → SQLite 生成新 generation，单事务原子发布；先建监听再枚举，扫描后回放事件）
  2. 依次驱动现有 disk / large / dupes / dev / smart 任务（前端不再编排）
  3. `cleanup_unified_scan_status` 返回小状态；`cleanup_unified_scan_cancel` 统一取消
- 带取消路径：`summarize_dir_cancellable_fast` 走 `walk_inventory_polled`（主线程轮询非 Sync 回调 + 原子标志唤醒 worker），不再降级串行。
- 详细矩阵与未完成重复遍历见 `01-production-scan-paths.md`。

---

## 4. 扫描速度（真实对照）

| 指标 | 审计基线 | c2cbcbc | Batch A | 提升/说明 |
|---|---:|---:|---:|---|
| HOME 开发扫描（1306 项目） | 60.7 s | 未单独实测（R9 FINAL 记录未跑基准；其 sizing 串行） | **39.91 s** | -34.2%；RSS 200 MB；含真实 cargo/git 子进程 |
| HOME 开发 sizing 阶段 | 12.52 s | 串行项目内遍历 | **4.88 s** | -61%；可取消并行 inventory + 全局并发预算 |
| HOME 开发 cargo metadata 探测 | 635 | 638 | **49** | -92.3%；Workspace 根 probe 一次，成员复用 |
| HOME 开发外部子进程 | 1,175 | 1,440（本轮首次测，含全局缓存/环境波动） | **555** | 目标 <200 未达；剩余主要来自 git worktree/仓库状态探测与工具版本/生态探针 |
| HOME 文件索引扫描（2.44M 项） | 旧 disk 87.1 s（语义不同：无索引写入） | 未单独实测 | **73.3 s** | 含 SQLite 索引写入 + 目录聚合 + Accounting；1.05 GB 索引；RSS 205 MB |
| 整盘 `/` 索引扫描（3.40M 项） | 旧 disk 101.2 s | 未单独实测 | **147.7 s** | **未达 45–60 s 目标**；含 1.55 GB 索引写入 |
| 带取消目录统计 `~/Develop/app` | 15.657 s（串行对照） | 约 15.6 s（串行） | **4.590 s** | 3.4×；633,776 文件与 allocated 字节完全一致 |
| 首页摘要（已有索引） | 无 | 无 | **0.09 ms**（HOME）/ 0.10 ms（整盘） | 目标 ≤300 ms PASS；从 index_accounting 读取 |
| Top 100 文件 / 目录 | 无 | 无 | 41 ms / 11 ms（HOME） | 目标未单列；可用 |
| 索引分页（offset 0, limit 100） | 无 | 无 | 约 1.1 s（HOME 首次实现，min=0 已改缓存计数） | 大 offset/过滤分页成本需继续优化 |
| 外部子进程 / 首结果延迟 / 增量无变化 / Desktop 扫描时间 | 9.33 s / 不支持 | 未测 | **未完成** | 首结果 ≤3 s 未实现流式模块发布；无变化重检在索引层 0.4 s 场景测试内通过（真实 2.4M 规模待测） |

---

## 5. 扫描覆盖（HOME 与整盘真实只读）

| 项 | HOME（`/Users/mengmian`） | 整盘（`/`） |
|---|---:|---:|
| 目录项（files+dirs+symlinks+other 中条目） | 2,441,174 | 3,395,058 |
| 文件对象（硬链接去重） | 2,358,306 | 3,257,551 |
| 目录 | 376,143 | 721,486 |
| 符号链接 | 52,362 | 138,972 |
| 不可访问/错误 | 3 | 289（权限等） |
| 数据量（logical / allocated） | 282.6 GB / 218.1 GB | 435.3 GB / 335.9 GB |
| 共享 / 未知 | 25.5 GB / 9.8 GB | 29.1 GB / 10.4 GB |
| 开发项目扫描（独立 dev 路径） | 1,306 项目 / 96 仓库 / 106 worktree / 394 候选 | —（dev 未以 `/` 全量重跑） |

- 权限不可读位置：HOME 3 处（含测试隔离路径）、整盘 289 处（与审计 286 同量级，系统目录/TCC）。
- 明确排除/不可访问明细、最大目录 Top100、未分类 Top100、漏扫反向验证与 R9-009/030 分层治理 **未在本轮完成**；现有 `scope.rs` 排除策略未改。

---

## 6. 空间统计与释放

- 统一模型 `AccountingSummary`（见 `10-space-accounting.md`）：字段含义、去重单位、置信度明确；`allocated_bytes` 物理去重估算、`unknown_bytes` 不参与可回收、`estimated_reclaimable_bytes` 限定可证明外部无引用，`observed_free_space_delta_bytes` 由执行前后 `statvfs` 提供。
- 与独立统计差异：HOME 索引物理估算 218.1 GB 与 `du`/旧 accounting 受 APFS 克隆与时间点差异影响，不能直接宣称精确相等；`accounting` 层硬链接去重与稀疏按块已验证；克隆部分共享无法精确量化（HOME unknown 9.8 GB）。
- 硬链接去重：索引按 `(dev, ino_hi, ino)`，HOME 去重 82,868；跨模块候选去重 **未完成**。
- APFS Clone：不再高估释放（真实 clonefile 测试，freed=0/shared>0，卷可用空间变化 <2MiB 验证）；最后一个克隆引用仍保守为 0，依赖实测 delta。
- 推荐清理空间/实际释放：`eligible/recommended` 业务填充未全面接入新会计；`cleanable=false` 已有测试归零；`buildBytes` 局部口径修正保留。
- 未归类空间：整盘/HOME 真实未分类 Top100 分析未重新产出（待在后续批次与覆盖率治理一起完成）。

---

## 7. SQLite 持久索引与增量

- 正式存储：SQLite WAL（`crates/muxlayer-index`），表结构见 `07-index-schema-and-migration.md`；单事务原子 generation、旧快照可读、崩溃回滚、损坏自动移开重建、只删索引不动业务表。
- 实时指标（自测：`muxlayer-index-bench`，Release，隔离 `/private/tmp`，合成深层目录/Unicode/长路径/硬链接/克隆/稀疏）：

| 指标 | 100k | 1M | 5M |
|---|---:|---:|---:|
| 文件条目（含硬链接别名） | 100,049 | 1,000,499 | 5,002,499 |
| 文件/目录项 | 112,689 | 1,125,635 | 5,627,635 |
| 目录 | 12,640 | 125,136 | 625,136 |
| 初始化耗时 (ms) | 3.2 | 1.8 | 2.3 |
| 写入耗时 (ms) | 1,591.0 | 16,468.6 | 86,485.7 |
| 收尾/聚合/提交耗时 (ms) | 146.8 | 1,175.6 | 18,842.1 |
| 写入总耗时 (ms) | 1,737.8 | 17,644.2 | 105,327.8 |
| 写入吞吐 (文件/秒) | 57,544.1 | 56,675.7 | 47,470.9 |
| 数据库大小 | 43,376,640 B (41.4 MB) | 437,444,608 B (417.2 MB) | 2,195,603,456 B (2093.9 MB) |
| WAL 峰值 | 42,786,232 B (40.8 MB) | 436,217,392 B (416.0 MB) | 2,192,235,552 B (2090.7 MB) |
| 峰值 RSS (KiB) | 21,936 KiB (21.4 MB) | 79,168 KiB (77.3 MB) | 210,224 KiB (205.3 MB) |
| 首页摘要 (ms) | 0.005 | 0.006 | 0.006 |
| Top 100 文件 (ms) | 5.5 | 22.1 | 43.0 |
| 分页查询 offset 10000/limit 50 或 0/100 (ms) | 2.0 | 8.1 | 32.0 |
| 身份查询 (ms) | 0.030 | 0.029 | 0.033 |
| 单文件更新+提交 (ms) | 0.013 | 0.013 | 0.013 |
| 批量更新 1000 行+提交 (ms) | 0.528 | 0.484 | 0.551 |
| 大目录改名 (ms) | 0.054 | 0.290 | 0.564 |
| 崩溃恢复 (ms) | 51.9 | 751.0 | 46,708.4 |

- 100k/1M/5M 合成数据含深层目录、长文件名、中文文件名、硬链接、APFS 全克隆对、稀疏属性；数据生成与写入在同一进程内。
- 写入为单事务（`BEGIN IMMEDIATE`），完成时一并计算目录聚合与 Accounting 并提交；`finishMs` 含聚合/Accounting/提交耗时。
- 最终版通过 `NOT INDEXED` 全表扫描避免大库随机索引查找，5M 收尾从 129.5 s 降至 18.8 s；5M 分页（offset 10000/limit 50）由 2.9 s 降至 32 ms（min=0 总数读取 generation 缓存）。
- 崩溃恢复：子进程打开同一 DB，在未提交事务中清空并重写，然后 `_exit(99)` 模拟崩溃；父进程重新打开并用已提交 generation 的摘要核对旧数据完好。5M 恢复 46.7 s 主要来自 2.19 GB WAL 回滚，是单事务大 generation 的已知代价。
- 版本迁移、WAL 并发读、取消/中断回滚、损坏库移开重建由 `crates/muxlayer-index/tests/index_test.rs` 覆盖。
- 实测环境：Apple M3 / 16 GiB / macOS 26.6.2 / APFS / 8 逻辑核，系统存在其他负载；页面缓存未清空，后两个规模相对偏热；结果仅作为趋势与门槛证据，不是绝对峰值。

- 真实 HOME 索引：1.05 GB / 2.44M 项；整盘：1.55 GB / 3.40M 项（≈430–450 B/目录项）。
- 重启恢复：Tauri 共享层测试证明新进程等价实例可直接从磁盘读取 summary/status，不重扫即可展示；首页摘要读取 0.09 ms。
- 增量：FSEvents 真实事件（创建/删除）→ 去抖队列 → 脏目录 diff → 新 generation 原子提交；事件丢失/游标不可证明 → 完整重扫；20 场景测试全部通过（细节与限制见 `09-incremental-20-cases.md`）。
- 数据库损坏：`open_or_recover` 移开坏库并重建（测试）；索引清空不触碰真实用户文件（只操作 index_* 表）。

---

## 8. Windows 状态（严格区分）

| 项目 | 状态 |
|---|---|
| 原生目录枚举 FileIdExtd/Both | 已实现；Mac 交叉编译通过；真机未运行 |
| 128-bit FileId / volume serial / AllocationSize / mtime+ctime | 已实现；交叉编译通过；真机未运行 |
| reparse/cloud/sparse/长路径/非跟随 | 已实现；交叉编译通过；真机未运行 |
| USN Journal 查询/读取/连续性错误 | 已实现；交叉编译通过；真机未运行 |
| ReadDirectoryChangesW 降级 | 已实现（含溢出标记）；交叉编译通过；真机未运行 |
| Coordinator Windows 接线 | 未完成（仅 macOS FSEvents 路径） |
| Windows 索引构建/基准/Desktop | 未编译/未运行（bundled SQLite 无法在本机交叉） |
| 真机运行时 | **BLOCKED**；真机基准 **NOT_EXECUTED** |

---

## 9. 自动化与测试

- `cargo test -p muxlayer-cleanup --offline --no-fail-fast`：**228 passed / 0 failed**（包含新增 R9 计量/克隆释放/取消并行/清单测试；环境依赖跳过：Cargo 1.94/1.95 缺失、隔离 pnpm corepack 无网络——测试内部显式 skip，不伪造通过）。
- `cargo test -p muxlayer-index --offline`：**34 passed**（4 单元：事件队列合并/溢出/USN 连续性/真实 FSEvents；21 增量场景；9 索引构建/查询/迁移/崩溃/并发 WAL）。
- `src-tauri cargo test --test cleanup_r9_unified_test`：**2 passed**；specta 导出测试通过。
- Windows 交叉：`cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` → 0 error。
- 前端：`tsc --noEmit` PASS；`vitest` cleanup/bindings/store 通过（含新增 `cleanupScan.test.ts` 3 tests）。
- 未执行：真实 Desktop 交互验收、真实 Windows 运行时、完整 Browser/UI 截图、全仓无关模块回归（仅改动触达范围）。

---

## 10. 数据安全

- 真实 HOME 与 `/` 仅只读扫描/索引写入 `/private/tmp` 并在结束后删除；未删除/移动/修改任何真实用户文件、Worktree、缓存、隔离区。
- 所有创建/删除/克隆/恢复/清理实验仅在 `TempDir` 与 `/private/tmp` 隔离目录。
- 未安装/切换工具链、未触发云下载、未修改系统权限/配置。
- 测试夹具清理记录见 `18-cleanup-ledger.md`。

---

## 11. Git 状态

- 起始 HEAD：`c2cbcbc87fdd0ea18f418e2c3ebd97830d493c33`（起始 tree `e911676714efe71dceda90b7733d80c0b0d38264`）
- 当前分支：`cleanup-engine-r9`
- 本轮新增提交：`a07c370`、`395444c`、`c4146d9`、复审修复与文档最终提交（`git log --oneline -10` 查看；最终 HEAD/tree 由交付回复给出）
- main：未修改（参考 `4fba70c` / 分支起点 main 未变）
- 工作区：见最终提交后记录（预期干净）
- push/tag/release：均未执行

---

## 12. 后续 Batch B 输入

- 已可复用：统一 Inventory/Accounting 数据结构与原生枚举（macOS 生产可用，Windows 编译可用）；SQLite 索引/Schema/增量/查询/基准；FSEvents 真实监听与 20 场景测试基线；APFS 克隆保守释放模型与观察 delta 字段；后端 coordinator 与索引 IPC。
- 新规则输入模型：`AccountingSummary` + `DirScanEntry` 字段（identity/clone/allocated_known/unknown/confidence）。
- 规则覆盖缺口（仍待 Batch B）：Java/Kotlin/Gradle/Android、容器/AI/国内软件、Windows 开发栈、浏览器/系统更新残留等（本轮未扩展规则）。
- 剩余安全问题：Windows 破坏性执行/隔离/恢复仍拒绝；跨模块候选去重未完成；`build - cleanable` 等业务口径仅局部修正。
- 适配要求：Batch B/D 需把 large/dupes/dev/smart 派生切到统一 Inventory/Index（消除 index/disk/dev/smart 多遍遍历），并接入 Desktop UI 的索引摘要/分页与事件刷新。

---

## 13. 独立复审

独立子代理复审发现 23 项（9 项中高/高：多 scope 唯一约束、增量孤儿与类型切换、取消部分枚举误删、同名目录重建、跨父移动、Accounting 克隆/硬链接、匿名字节、FSEvents cursor/lost 等）；其中 22 项已修复并回归，1 项低影响未修（`BuildReport.elapsed_ms` 仅含收尾计时）；Windows nlink 未知语义做了保守修正但仍需 Windows 侧批量获取/验证。完整逐项记录与复验见 `16-independent-review.md`。

---

## 14. 最终门禁摘要

完整逐项状态与证据见 `17-final-gates.md`。**A44 Batch A Overall = PARTIAL/FAIL（未完成）**，不得按 R9 Batch A 完成或可发布处理。
