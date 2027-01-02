# R9 Batch A Production Closure（A4）合并报告

**结论：PARTIAL（阶段性完成，不可宣称全部通过）。**

- 分支：`cleanup-r9-a4`（从 `main` `b15caf5` 创建，未合入 `main`，未 push/tag/release）。
- 本轮已完成并验证：空间三层字段契约与版本化缓存失效、多扫描根分类一致性（脚本 + 生产分类测试）、Smart 精确时间失效、文件指纹钠秒级 ctime 与 schema v6 迁移、全局候选中心接入统一隔离清理计划/执行/恢复/历史（含开发者候选前置与执行前重校验）、统一候选前端页面、首条结果固定 2.6–3.1 秒耗时根因修复。
- 本轮未完成：真实整盘/ HOME 的三轮基准复测、B01–B12 消融、heap profile、Disk 完整内存树退役与按需加载生产接入、Large 对象级增量、Workspace/Repository/Worktree/Asset 定位依赖链、134 子进程逐项目归因、三次独立扫描对账、C01–C10 剩余阶段、Desktop D01–D40、Windows 原生验收、P21/P22/P24/P26/P27 真实物理实验、真实数据上的空间业务数字。
- 全部验证均在隔离临时夹具上执行；未触碰真实用户文件；未替换系统 MuxLayer。

## 1. 本轮代码提交

| 提交 | 内容 |
|---|---|
| `6c3c390` | 空间三层字段拆分（`estimated_physical_releasable_bytes`）+ 缓存版本校验；Smart 精确过期时间；指纹 ctime 纳秒；coverage 分类绝对路径化与多根一致性测试 |
| `1dc6849` | 全局候选中心接入统一 `fileplans` 计划/隔离/恢复/历史；开发候选 `revalidate_candidate` 计划时与执行前双重校验；统一候选页面与 IPC |
| `49d0a85` | 移除扫描前同步应用预热（固定 2.6–3.1s），Smart 改用轻量应用快照；Apps 页面按需富化 |
| `c8e967c` | 跨模块合并/保留副本父目录阻断/计划后保护变化/部分失败重规划/恢复的一致性测试 |

## 2. 关键改动与验证

### 2.1 空间三层契约（Q4）

- 索引/磁盘物理层：`AccountingSummary.estimated_reclaimable_bytes` 改名为 **`estimated_physical_releasable_bytes`**，注释明确“仅假设整个统计范围被移除时的物理空间估算，不是清理建议，禁止作为用户可清理空间展示”。
- 业务/选择层：`GlobalAccounting` / `CandidateAccounting` 保留 `eligible_bytes`、`recommended_bytes`、`selected_bytes`，仅在选择集合上计算 `estimated_reclaimable_bytes`。
- 执行层：`AccountingSummary` 增加 `selected_bytes`、`purged_bytes`，保留 `quarantined_bytes`、`observed_volume_delta_bytes`；`GlobalAccounting` 增加 `purged_bytes`。
- 版本兼容：新增 `ACCOUNTING_CONTRACT_VERSION = 2`；`index_accounting.summary_json` 写入 `accountingVersion`；`AccountingSummary::from_json_checked` 拒绝旧字段/缺失版本/未来版本/损坏 JSON，索引读取与增量会计回退为安全重算。
- 验证：
  - `cargo test -p muxlayer-cleanup accounting:: --lib`：10 passed（含旧 JSON 不映射到新字段、执行层字段独立测试）。
  - `cargo test -p muxlayer-index --test index_test stale_missing`：旧 v1 JSON、未来版本、损坏 JSON、旧缓存后增量同步均触发重算。
  - 前端 `src/lib/cleanupUnifiedApi.ts` 类型同步；`tsc --noEmit` 通过。

### 2.2 多扫描根分类一致性（Q5）

- 修复 `scripts/cleanup-engine-audit/a3_coverage_report.py`：分类输入从“相对扫描根路径”改为绝对路径组件，修正 `"/library/"` 等带前导斜杠规则在 HOME 根下失效导致的分类漂移（实测 `Library/Application Support/...` 之前为 `unclassified`，现与 `/` 根一致为 `app_data`）。
- 新增脚本单测 `scripts/cleanup-engine-audit/test_a3_coverage_report.py`：3 passed（绝对路径不依赖根、缺祖先上下文保守降级、marker 证据存在时生效）。
- 生产分类验证：`crates/muxlayer-index/tests/derive_test.rs::file_categories_are_invariant_across_scan_roots` 验证同一文件在 `base`、`Library`、`Library/Caches`、`.../app`、`project`、`target` 多个扫描根下类别一致；仓库 marker 在扫描根外时保守降级为 `other`，不猜测为开发项目。
- 真实整盘重分类复测尚未执行。

### 2.3 Smart 精确时间失效

- `SmartRuleCacheEntry` 增加 `expires_at_ms`；`app_logs`、`crash_reports`、`user_temp.files`、`user_temp.dirs` 收集器计算下一次年龄阈值跨越的精确时间；输入被 800 上限截断时返回 `Some(now_ms)` 保守下一轮重算。
- `smart_api` 移除 `day_bucket`，按每条规则 `expires_at_ms <= now_ms` 精确失效，其余规则继续复用。
- 验证：
  - `smart_rule_cache_test::time_threshold_crossing_is_tracked_at_exact_timestamp_not_day_boundary`：同一 UTC 日内 1.5 秒后跨越阈值，缓存记录精确时间戳并在跨点时纳入文件。
  - `smart_api::tests::expired_time_rules_trigger_at_exact_timestamp_only_for_that_rule`。

### 2.4 文件指纹时间精度与缓存可信失效

- `MetaExt` 增加 `ctime_ns`；`ContentFingerprint` 改用 `ctime_ns`；`CONTENT_FINGERPRINT_VERSION` 1→2；`SnapFile` 增加 `ctime_nsec`，派生快照与直接快照均保留纳秒 ctime。
- 索引 schema v5→v6：迁移仅重建可丢弃的 `index_content_fingerprints`（使用 `ctime_ns` 并清空旧毫秒行），不触碰业务数据。
- 验证：
  - `dupes_fingerprint_cache_test::sub_millisecond_ctime_change_invalidates_cached_fingerprint`：同一毫秒内 1ns ctime 差异使缓存 miss 并重新哈希。
  - `index_test::v5_fingerprint_cache_migrates_to_ctime_ns_and_drops_old_rows`：旧表迁移到 v6，旧行不被重新解释。
  - 缓存仍不是清理授权依据：执行前 `verify_duplicate_copy`/`verify_duplicate_keep` 重新校验身份与完整 SHA-256。

### 2.5 全局候选生产链路（Q12）

- 后端：
  - `CleanupCandidate` 增加后端私有 `CandidatePlanHint`（不序列化给前端），由 Smart/Large/Dupes/Developer 适配器填充扫描身份、规则、保留副本、SHA-256、开发者候选快照。
  - `GlobalCandidateSet::selected_candidates` 与 `summarize_selection` 共用保护/保留副本/父子重叠规则；`create_global_plan` 只接受允许候选，任何受保护/保留副本冲突返回 `PROTECTED`。
  - 统一计划通过 `create_file_plan` 生成（`source="global"`），走既有隔离、恢复、清空、历史管线；开发者候选在计划创建时与隔离执行前均调用 `revalidate_candidate`（Cargo 锁、工具链、git tracked、授权根）。
  - 新 IPC：`cleanup_global_plan_create`；已重新生成 `src/lib/bindings.ts`。
- 前端：新增 `/cleanup/global` 全局候选页面（动态选择、`selected/eligible/recommended/estimatedReclaimable` 统计、生成统一计划并复用 `FilePlanDialog`）。
- 验证（隔离夹具，真实文件移动/恢复）：
  - `cleanup_r9_global_plan_test::global_selection_creates_executes_quarantines_restores_and_records_history`：选 Large+Dupes+Smart → 统一计划 → 执行隔离 → 原路径消失 → 隔离列表 → 恢复 → 历史存在；选择 ineligible 重复项返回 `PROTECTED`。
  - `cross_module_merge_keep_protection_change_and_partial_failure_are_enforced`：同一物理文件跨 Large+Dupes 合并为单计划项（P17/P23）；计划后新增保护规则使执行跳过且文件保留（P28）；计划后修改文件导致该项不完成、另一项完成隔离，恢复成功（P29/P30 部分）。
  - 模型级：`candidates::tests::parent_directory_containing_duplicate_keep_is_blocked_for_global_selection`（P25 模型级阻断）。

### 2.6 首条结果固定延迟（Q7 部分）

- 根因（实测确认）：`run_coordinator` 在索引同步前同步执行应用发现预热，内部为每个应用启动 `codesign`/`mdls`；夹具运行产生 141 个 `codesign` + 71 个 `mdls`，`warm_apps = 3119ms`，完全阻塞首条结果。
- 修复：移除扫描前同步预热；Smart 模块内部按需刷新，并使用 **轻量应用发现**（不逐应用跑 codesign/Spotlight）；Apps 页面打开时再富化完整签名/最近使用信息。
- 同一夹具 debug 单次观测（详见 `evidence/coordinator-phase-fixture.json`）：
  - 修复前：`warm_apps=3119ms`，`indexing=815ms`，`first_result_ms=3929ms`。
  - 修复后：`indexing=834ms`，`first_result_ms=831ms`（另两次观测 562ms/612ms）。
- 仍未做：真实 HOME/整盘 release 三轮复测；B01–B12 消融；heap profile；Disk 按需加载。

## 3. 回答 15 个问题

| # | 问题 | 当前答案 |
|---|---|---|
| 1 | 实际有多少满足清理条件的空间？ | **真实数据未测**。业务层 `eligible_bytes` 由全局选择集合计算，夹具验证通过；未在真实 HOME/整盘重扫统计。 |
| 2 | 实际有多少建议清理空间？ | **真实数据未测**。`recommended_bytes` 定义与选择层实现一致，夹具验证；无真实扫描新数据。 |
| 3 | 用户选择后预计真正释放多少？ | 选择集合上 `estimated_reclaimable_bytes` 仅按物理身份去重、排除外部共享/未知；夹具验证 `reclaimable ≤ selected`。真实磁盘未复测，且仍为估计值，与隔离/清空后的观测增量分列。 |
| 4 | 333.10GB 旧字段语义是否彻底隔离？ | **代码层已隔离**：索引/扫描层字段改名 `estimated_physical_releasable_bytes`，旧 JSON 版本失效重算，前端类型同步；`estimated_reclaimable_bytes` 只保留在业务候选/选择层。历史 v2 报告中仍保留旧字段名文本，未改写历史证据。 |
| 5 | 同一文件跨扫描根是否分类一致？ | **脚本与生产分类测试通过**；真实 HOME/整盘重扫复核未执行。 |
| 6 | 实际仍存在多少稳定漏扫对象和漏扫字节？ | **未重新对账**；三次独立扫描（A→正式→B）与差异字节数尚未实现/执行。 |
| 7 | 整盘扫描 91 秒的主要成本是什么？ | **尚未完成逐层消融**。已确认并消除的是固定 `warm_apps` 2.6–3.1s 阻塞；91 秒内部构成仍需 B01–B12 与 profiling。 |
| 8 | 自然复扫 134 个子进程为什么产生？ | 现象与进程名确认（cargo 75 + git 47 等），触发路径为 Dev 模块 `affected_by_changes`；**逐项目/规则失效原因链尚未输出验证**。 |
| 9 | 修改单项目/文件/缓存/重复组分别重算多少对象？ | v2 已有：12 项目→1、单文件仅1对象、规则级缓存、重复组局部更新；本轮新增 Smart 规则精确时间失效。未重新做完整对象计数矩阵。 |
| 10 | 完整内存 Disk 树是否退出生产关键路径？ | **否**，仍未完成。 |
| 11 | 真实 HOME/整盘内存是否达标？ | **未复测/未达标**；v2 峰值 827.6/1097.5MiB 仍为最近真实数据，heap profile 未做。 |
| 12 | 全局候选是否贯通真实选择、计划、执行与恢复？ | **后端与前端页面已接入**：Smart/Large/Dupes 走统一隔离计划并可恢复/历史；Developer 候选必须通过 `revalidate_candidate` 才可进入计划与执行；真实 Desktop 交互未验证（锁屏），真实物理实验覆盖 P17/P23/P28/P29/P30（部分），P21/P22/P24/P26/P27 未执行。 |
| 13 | 原先开放问题关闭多少？ | 本轮关闭/推进：空间字段语义、跨根分类、Smart 时间失效、指纹精度、统一候选→计划/隔离/恢复/历史、首条固定延迟根因。仍开放：真实性能/内存目标、B01–B12、Disk 按需加载、Large 对象级增量、134 子进程归因、三次覆盖对账、剩余崩溃阶段、偶发测试、Windows/桌面验收、其余 P 实验。 |
| 14 | 真实 Desktop 和 Windows 验证到什么程度？ | **本轮未推进**：Desktop 锁屏外部阻塞、Windows 环境阻塞仍在；不得把单测/进程启动算作真实验收。 |
| 15 | 当前是否具备进入 Batch B 的工程条件？ | **尚不具备**。空间可信与统一清理链路已向前推进，但真实性能/内存达标、真实覆盖对账、完整对象级增量和 Desktop/Windows 验收仍缺。 |

## 4. 验收状态独立拆分

| 状态 | 结果 | 说明 |
|---|---|---|
| CORE_ENGINE_CLOSURE | PARTIAL | 空间契约、分类、Smart 时间、指纹、全局计划链路通过测试；Disk 按需加载/Large 增量/剩余物理实验未完成 |
| MACOS_BACKEND_CLOSURE | PARTIAL | 索引/清理/全局计划后端测试通过；真实 HOME/整盘性能内存未复测 |
| MACOS_DESKTOP_CLOSURE | BLOCKED | 锁屏环境未变化，D01–D40 未验证 |
| WINDOWS_IMPLEMENTATION_CLOSURE | PARTIAL | 本轮未重跑 Windows 交叉编译；v2 状态保持 |
| WINDOWS_NATIVE_QUALIFICATION | BLOCKED | 无 Windows 原生环境 |
| CROSS_PLATFORM_RELEASE_READINESS | NOT_READY | 不得发布/合入 |

## 5. 本轮验证汇总

| 命令 | 结果 |
|---|---|
| `cargo test -p muxlayer-cleanup --lib` | 69 passed |
| `cargo test -p muxlayer-cleanup`（各集成测试，除 rust_profile 环境问题） | 全部 PASS |
| `cargo test -p muxlayer-index` | 77 passed（含 derive/incremental/index/preview 等） |
| `python3 scripts/cleanup-engine-audit/test_a3_coverage_report.py` | 3 passed |
| `cargo test --manifest-path src-tauri/Cargo.toml --lib` | 2308 passed / 5 ignored |
| `cargo test --manifest-path src-tauri/Cargo.toml --test cleanup_r9_global_plan_test` | 2 passed |
| `cargo test --manifest-path src-tauri/Cargo.toml --test cleanup_r7_test --test cleanup_fault_injection_test` | 18 passed |
| `cargo test --manifest-path src-tauri/Cargo.toml --test cleanup_r9_a11_final_test production_coordinator...` | PASS |
| `pnpm exec tsc --noEmit` | PASS |
| `pnpm exec vitest run` | 83 files / 1148 tests passed |
| `cargo test -p muxlayer-cleanup --test rust_profile_test` | 5 FAILED，原因为本机 sccache 配置禁止 incremental compilation（`sccache: incremental compilation is prohibited`），属既有环境问题，与本次改动无关，已如实记录未解决 |

## 6. 剩余工作（下一轮继续）

1. 真实 HOME/整盘 release 至少三轮基准：记录逐轮数据、中位数/范围、真实耗时分布；补齐 B01–B12 同数据集消融；真实 heap profile。
2. Disk 完整内存树退役 + SQLite 目录按需加载生产接入；新旧快照驻留控制；Large 对象级增量；Workspace/Repository/Worktree/Asset 依赖与精确失效。
3. 输出 Dev 每项目/规则/仓库失效原因链，关闭 HOME/整盘 134 子进程归因。
4. 三次独立扫描对账（A→正式→B），差异按身份/元数据/时间/字节/策略/权限分类，查清稳定漏扫与 HOME/整盘未分类差异；真实十类 Top100 与 Batch B 规则缺口排序。
5. 补齐 P21/P22/P24/P26/P27 真实隔离物理实验、C01–C10 剩余崩溃阶段、两次偶发测试根因、Clippy 新增警告治理、门禁重判。
6. Desktop 真实验收能力（可交互会话 + Tauri WebView 自动化）与 Windows 真机验收任务；准备独立环境执行包，不再阻塞核心工程工作。
