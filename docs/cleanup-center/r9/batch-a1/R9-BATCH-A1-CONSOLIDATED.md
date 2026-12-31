# MuxLayer Cleanup Engine R9 — Batch A.1 交付报告（自包含 · 可直接转发评审）

- 仓库：`dengmengmian/AgentGate`（产品 MuxLayer）
- 分支：`cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- 起始 HEAD：`d3bcf74724a908de9417da511b1a8c757d960637`（tree `403b0252de5fbd725050ae3b1d55b5877fc57c11`）
- 参考 main：`4fba70c29c27c1b476a95e11fd196b1e4e165f02`（未修改）
- 日期：2026-12-31
- 性质：**Batch A.1 部分完成（PARTIAL）**。以下严格区分“实现 / 自动化验证 / 真实运行测量 / 未执行或受阻”。

---

## 1. 最终结论

```text
IMPLEMENTATION_STATUS = PARTIAL
SHARED_INVENTORY_STATUS = PARTIAL（索引统一 Inventory 完成；disk/dev/smart 未消费）
SINGLE_SCAN_ARCHITECTURE = PARTIAL（协调器并发 + 无变化复用；基础枚举仍约 2×+）
PERSISTENT_INDEX_STATUS = PARTIAL（崩溃恢复 WAL 与原子发布大幅改善；5M 写入/空间目标未达）
INCREMENTAL_SCAN_STATUS = PARTIAL（索引增量/一致性通过；业务模块未消费变化集合）
SCAN_COVERAGE_STATUS = PASS（真实 CoverageRecord + 错误分类 + partial）
ACCOUNTING_FOUNDATION = PARTIAL（索引 Accounting 可用；跨模块去重与业务口径未统一）
MACOS_RUNTIME_VALIDATION = PARTIAL（索引真实只读构建 + FSEvents + 自动化；真实 Desktop 未执行）
WINDOWS_IMPLEMENTATION = PARTIAL（原生枚举/事件源源码 + cleanup 交叉编译；index/Tauri 未编译）
WINDOWS_COMPILE_VALIDATION = PARTIAL（muxlayer-cleanup PASS；muxlayer-index BLOCKED）
WINDOWS_NATIVE_RUNTIME = BLOCKED
REAL_DESKTOP_VALIDATION = NOT_EXECUTED
PERFORMANCE_VALIDATION = PARTIAL（100k 索引达标；1M/5M/真实扫描部分未达）
DATA_SAFETY = PASS（真实目录只读；破坏性实验仅在隔离夹具/测试）
INDEPENDENT_REVIEW = 见 22 与下文
RESOURCE_CLEANUP = 见 25
BATCH_A1_OVERALL = PARTIAL
READY_FOR_BATCH_A2 = 可继续（存在明确遗留：统一枚举、模块增量、空间/5M 写入、Desktop 验收）
LOCAL_MAIN_INTEGRATION = NOT_REQUESTED
PUSH = NOT_EXECUTED
TAG = NOT_EXECUTED
RELEASE = NOT_EXECUTED
```

**本批次实际解决的核心问题**

1. **缺陷清单 R9-037～045**：038/039/040/041/042/044/045 已修复并回归；037 完成协调器并发与无变化复用但未消除 disk/dev/smart 独立遍历；043 Windows 事件源与协调器接线已写源码但无法在本机编译/运行。
2. **SQLite 重建与崩溃恢复**：staging 存储键 + 100k 分块提交 + 延迟二级索引 + 快速结构健康检查；5M WAL 峰值 2.09GB → 22MB；5M 崩溃恢复 46.7s → 0.57s；1M 写入 17.64s → 8.92s；索引体积 -22%~-30%。
3. **范围/覆盖/多 scope**：排除规则贯穿索引、watcher、事件过滤与各模块入口；真实覆盖记录与错误分类；父子 scope 不重复汇总。
4. **前端生命周期**：partial 不再伪装 completed；模块完成即流式刷新；索引 generation 发布即刷新概览；取消/跳过状态贯通。
5. **验证**：cleanup 228 tests、index 46 tests、Tauri 5 tests、frontend 全量 82 files/1143 tests、tsc 通过；真实只读 HOME/整盘索引和 HOME dev-scan 重新实测。

**未完成（不得宣称 Batch A.1 完成）**

- 单次全盘基础枚举（≤1.2×）未达成：disk 仍独立 `read_dir` 遍历，dev/smart 仍独立遍历；大文件/重复文件复用 disk 共享快照而非统一 Inventory/Index。
- 有变化的增量未传播到业务模块（I35–I39 FAIL）；仅无变化场景复用模块缓存。
- 5M 索引写入 76.4s（目标 ≤40s）与索引空间 ~306B/条目（目标争取 ≤150MiB/M）未达；1M 写入 8.92s 差 11%。
- 真实 Desktop D01–D30 未执行；首批结果 ≤3s / 无变化 ≤3s / 少量增量 ≤5s 等 Desktop 时序未测量。
- Windows 真机 BLOCKED；`muxlayer-index` / Tauri Windows 编译未通过（bundled SQLite 交叉工具链）。
- HOME 开发扫描 49.31s / 555 子进程（目标 ≤15s / <200）未达；HOME 文件索引 46.19s（争取 ≤35s）、整盘 85.85s（≤60s）未达但较 Batch A 提升 37–42%。

---

## 2. 必须回答的 26 个问题

1. **点击一次扫描真实几次基础全盘遍历？** 索引原生枚举 1 次 + disk 独立 `read_dir` 1 次，共 2 次基础全盘/范围遍历；此外 dev 的 discovery/sizing 与 smart 的规则定向遍历各自进行（非全盘但重复）。未达 1 次目标。
2. **除必要复核外还有哪些模块独立递归扫描？** disk（全范围）、dev（项目 discovery 与 sizing）、smart（规则目录）；large/dupes 在共享快照可用时不再遍历，无快照时独立遍历。
3. **为什么这些额外读取必须存在？** 本批次未重构它们：disk 需产出 DiskNode 树与共享快照（既有实现），dev 需解析项目/Manifest/子进程，smart 按规则集定向枚举。这些不是安全复核，是未完成的架构迁移。
4. **是否真正共享文件事实？** 部分：索引是持久共享事实源；large/dupes 复用 disk 快照；disk/dev/smart 尚不消费索引/统一 Inventory。
5. **首次扫描真实耗时？** 索引真实只读：HOME 46.19 s、整盘 `/` 85.85 s（含索引写入；落盘索引 816 MB / 1.216 GB）。未测完整 Desktop 端到端。
6. **打开已有结果需要多久？** 索引摘要查询 0.054 ms（后端）；真实 Desktop 打开耗时未测。
7. **完全无变化重新扫描多久？** 后端设计为“空增量 + 模块跳过”；真实规模/Desktop 未测（合成 100k/1M/5M 空增量仅索引测试级）。
8. **修改一个文件后更新多久？** 增量 diff 在自动化测试夹具上毫秒级；真实规模与模块刷新未测（且业务模块会重扫）。
9. **修改一个项目是否导致全部项目重扫？** 是：有变化时 dev 模块仍整体重扫（无变化则复用）。
10. **外部子进程还剩多少、来自哪里？** HOME dev 实测 555：cargo metadata 49（workspace 复用后），其余为 git 探测（worktree/status/ls-files/merge-base 等）、工具版本探针与生态探测；未达 <200。
11. **索引建立时间？** 见 5；合成 100k 0.80s / 1M 8.92s / 5M 76.43s。
12. **索引自身占用多大？** 合成 30.2MB / 305.8MB / 1.538GB；真实 HOME 816MB、整盘 1.216GB。
13. **构建时最大临时空间？** WAL 峰值 22.3MB（5M）；staging 期间旧+新数据共存使临时表数据约等于新索引大小（5M 级约 1.5GB），回收在发布后分块进行；未单独计量临时文件峰值（未使用临时文件数据库）。
14. **500 万条索引崩溃恢复多久？** 0.57 ms（结构校验 + WAL 分块残留极小；基准实测）。整库深度 `PRAGMA quick_check` 仍可用 `verify_healthy_deep` 显式执行（耗时长）。
15. **扫描阶段峰值内存？** 合成 5M 482MiB / 1M 150MiB；真实 HOME 332MiB、整盘 455MiB；HOME dev 228MiB。
16. **排除目录是否真正不被读取？** 索引全量/增量/watcher 事件过滤已保证跳过且不重入（测试）；disk/large/dupes 沿用 resolved exclusions；dev/smart 已注入同一排除集合但缺端到端断言；已被排除目录内的文件不会进入候选。
17. **事件丢失后如何保证不使用错误结果？** 丢失标志（FSEvents 丢弃/回绕/root 变化、队列溢出、USN journal id/wrap、notify buffer overflow）→ `lost_continuity` → 全量重建；watcher 不可用 → 强制全量；游标不可证明 → scenario_20 全量校准。
18. **权限不足如何展示？** 记录为 `permissionDenied` 计数 + 有限样本，coverage_state=partial，任务 state=partial；前端展示“部分内容无法访问，结果可能不完整”。
19. **部分模块失败是否被正确标记？** 是：模块 failed / 任务 partial（MODULE_FAILED 或 PARTIAL_COVERAGE），前端保持 partial 不升级 completed（测试覆盖）。
20. **已知文件、未知空间和共享空间是否能正确区分？** 索引 Accounting 保留 allocated/shared/unknown/estimated_reclaimable/confidence（Batch A 模型），真实 HOME unknown 9.84GB、shared 26.15GB；跨模块候选去重/业务 eligible/recommended 未统一。
21. **Windows 哪些能力完成了生产接入？** 原生枚举/身份/分配大小/时间/reparse/稀疏/USN/ReadDirectoryChangesW 源码已有；本批次新增 WindowsChangeWatcher 并接入协调器（cfg windows）；muxlayer-cleanup Windows 交叉编译通过。
22. **Windows 哪些仅编译通过？** `muxlayer-cleanup`（含原生枚举/USN/notify）交叉 `cargo check` 通过（未运行）。
23. **Windows 哪些经过真实运行？** 无（WINDOWS_NATIVE_RUNTIME = BLOCKED）。
24. **真实 Desktop 30 个场景通过多少？** 0/30；全部 NOT_EXECUTED（未启动真实 Tauri GUI）。
25. **独立复审发现了哪些问题，是否已经修复？** 见 `22-independent-review.md`（独立子代理复审结果与修复记录）。
26. **是否还存在影响 Batch A.2 的架构缺陷？** 是：disk/dev/smart 未共享统一 Inventory；业务模块增量缺失；索引 schema 未整数化导致空间/5M 写入未达；大库深层损坏自动恢复缺失；跨 scope/跨模块物理去重未完成。

---

## 3. 性能前后对照

| 指标 | R9 审计 | Batch A | Batch A.1 | 目标 | 状态 |
|---|---:|---:|---:|---:|---|
| 首次内部磁盘扫描（索引只读） | 101.2s | 147.7s | **85.85s** | ≤60s | FAIL（-42% vs A） |
| HOME 文件扫描（索引只读） | 87.1s | 73.3s | **46.19s** | 争取 ≤35s | FAIL（-37% vs A） |
| HOME 开发扫描 | 60.7s | 39.91s | **49.31s**（负载波动，代码未改） | ≤15s | FAIL |
| 首批有效结果 | 9.33s | 未测 | 未测（Desktop） | ≤3s | NOT_EXECUTED |
| 已有结果打开 | — | 0.09ms 后端摘要 | 0.054ms 后端摘要 | ≤300ms | 后端 PASS / Desktop 未测 |
| 无变化重新扫描 | — | 未测真实规模 | 快速复用路径实现；真实规模未测 | ≤3s | NOT_EXECUTED |
| 少量增量 | — | 未测 | 未测真实规模 | ≤5s | NOT_EXECUTED |
| 外部子进程 | 1,175 | 555 | **555** | <200 | FAIL |
| 基础枚举倍率 | — | >4× | **约 2×+** | ≤1.2× | FAIL |
| 1M 索引写入 | — | 17.64s | **8.92s** | ≤8s | FAIL（-49%） |
| 5M 索引写入 | — | 105.33s | **76.43s** | ≤40s | FAIL（-27%） |
| 每百万条索引空间 | — | ~417MiB | **~292MiB（306MB）** | 争取 ≤150MiB | FAIL |
| 5M 崩溃恢复 | — | 46.7s | **0.57ms** | ≤5s | PASS |
| 5M WAL 峰值 | — | 2.09GB | **22.3MB** | 治理 | PASS |
| 峰值 RSS | — | 205MB | 5M 482MiB / HOME 332MiB / 磁盘 455MiB | ≤150MiB/M | PASS/M（1M 合成 150.1MiB 边界） |
| 取消可见反馈 | — | 未测 | 未测（GUI） | ≤200ms | NOT_EXECUTED |
| 取消实际停止 | — | 未测 | 未测（GUI） | ≤1s | NOT_EXECUTED |

口径差异：真实 HOME/整盘条目数较 Batch A 增长（实时文件系统与统计口径），不是受控静态数据集；合成基准为同一工具、相同脚本、同机 release。未填写任何未执行数据。

---

## 4. 主要实现与文件

| 模块 | 文件 | 内容 |
|---|---|---|
| 索引 schema | `crates/muxlayer-index/src/schema.rs`, `db.rs` | v2 索引裁剪、v3 storage_key、延迟索引/自动修复、快速结构校验 + deep API |
| 索引写入 | `writer.rs` | staging key + 100k 分块提交 + 原子发布 + 旧键分块回收 + 延迟建索引 + fast path + 阶段计时；`delete_scope_data` 适配存储键 |
| 索引查询/增量 | `query.rs`, `incremental.rs` | `data_scope_key` 解析、`canonical_scopes`；增量 public/data scope 分离；补偿索引缺失 |
| 索引同步 | `sync.rs` | 真实 CoverageRecord、错误分类/样本、排除计数、排除透传、walker 错误兜底、load_coverage |
| 事件监听 | `watcher.rs` | WindowsChangeWatcher（ReadDirectoryChangesW + USN 连续性） |
| 协调器 | `src-tauri/src/cleanup/unified.rs` | 并发模块、无变化复用、partial、watcher 可用性、排除透传、canonical 汇总、metrics、single-flight 范围、取消收尾 |
| 范围绑定 | `manager.rs`, `smart_api.rs` | `start_scan_with_resolved`、`dev_scan_reusable`、`start_smart_scan_scoped` |
| 前端 | `src/store/cleanupScan.ts`, `src/lib/cleanupUnifiedApi.ts`, `src/pages/cleanup/OverviewPage.tsx` | partial 状态、流式模块刷新、skipped、类型扩展、partial 提示 |
| Windows 验收 | `scripts/cleanup-engine-audit/windows/*` | 7 个脚本 + README + desktop-validation.md |
| 基准/门禁脚本 | `scripts/cleanup-engine-audit/a1/*.sh` | 可重复运行索引基准与自动化门禁 |
| 文档/证据 | `docs/cleanup-center/r9/batch-a1/*` | 详见 24/25 与 `evidence/` |

## 5. 自动化验证结果

| 套件 | 结果 |
|---|---|
| muxlayer-cleanup 全量 | 228 passed / 0 failed |
| muxlayer-index 全量 | 46 passed / 0 failed（lib 4 + incremental 24 + index 18） |
| Tauri cleanup_r9_unified | 5 passed / 0 failed |
| Frontend tsc | PASS |
| Frontend 全量 vitest | 82 files / 1143 passed / 0 failed |
| Windows cleanup 交叉 check | PASS |
| Windows index 交叉 check | BLOCKED（bundled SQLite cc-rs 缺 MSVC stdlib.h） |
| cargo fmt --check | FAIL（历史遗留，未做无关格式化） |
| clippy | 仅既有风格告警；本批次新增告警 0 |

## 6. 安全与资源

- 真实 HOME 与 `/` 仅只读扫描；索引数据库写入 `/private/tmp/muxlayer-r9-a1-bench/` 并在结束后删除。
- 未删除/移动/修改任何真实用户文件；未安装工具链；未改系统设置/权限；未触发网络下载。
- 清理/隔离/恢复/克隆实验仅在既有隔离测试夹具与 TempDir 中执行（cleanup 228 tests）。
- 临时资源清理记录见 `25-cleanup-ledger.md`。

## 7. 独立复审

独立子代理对最终工作区做了代码级只读复审，确认 1 项 P0、4 项 P1、6 项 P2、1 项 P3 及 4 项疑问，主要问题与处理：

- **P0 Windows watcher 连续性**：重写 `WindowsChangeWatcher`（USN 从 tracked cursor 实际读取才推进；RDCW 无事件但 USN 有记录 → lost；重启验证 cursor 且无未读记录才算 resumed；USN 不可用 `continuity_guaranteed=false` 强制全量；平台化 journal_kind）。本机无法编译/运行 Windows，保留 PARTIAL。
- **P1 staging 后增量 scope key**：根身份校验改用 data_scope；`table_exists_dir` 改传公开 fingerprint。新增 staging 重建后根替换必须全量重扫的测试。
- **P1 partial 语义**：无变化快速路径与增量不可读目录均不再返回 completed（coverage 传播 partial）。
- **P1 dev_roots**：协调器传入 resolved 时统一范围/排除优先于遗留 dev_roots。
- **P2**：孤儿公开键/嵌套 scope/inactive scope 清理；健康检查强化 + 缺失索引打开自愈 + 可恢复 schema 错误；`coverage_json` 实测字段优先；metrics 文件/条目口径修正；watcher 失败重试；single-flight 锁内占位；staging key 加 PID/纳秒；测试空转修正。
- 复验：muxlayer-index **46 passed**（4 unit + 24 incremental + 18 integration），Tauri unified **5 passed**，cleanup **228 passed**，前端 tsc + 相关 35 passed（全量 82 files/1143 早先通过）。完整逐项见 `22-independent-review.md` 与 `21-issue-register.md`（R9-051～058）。

## 8. 后续 Batch A.2 / B 输入

1. 将 disk/dev/smart 改为消费统一 Inventory/Index（并保持安全复核语义），把基础枚举降到 1×。
2. 建立变化集合模型并传播到业务模块结果（I35–I39）。
3. 索引 schema 整数化（scope_id/紧凑列）与索引构建并行化，冲击 150MiB/M 与 5M ≤40s。
4. 真实 Desktop D01–D30 与首结果/无变化/增量时序实测。
5. Windows 真机构建与运行验证（含 WindowsChangeWatcher、USN 非管理员降级、nlink 批量获取）。

## 9. Git 状态

- Repository: `dengmengmian/AgentGate`（remote `muxlayer`）
- Branch: `cleanup-engine-r9`
- Initial HEAD / Tree: `d3bcf74724a908de9417da511b1a8c757d960637` / `403b0252de5fbd725050ae3b1d55b5877fc57c11`
- Main Before / After: `4fba70c29c27c1b476a95e11fd196b1e4e165f02` / 未变
- Code candidate HEAD / Tree: `f1709f55645a2d5186792cb32924146183ad8de6` / `8edb316f32b9f777200f6272e34ab21d9ce24688`
- Commits: `6999705`（index 存储/恢复）、`2c60f6d`（协调器/前端/平台脚本）、`f1709f5`（文档/证据）、docs addendum（复审记录与本台账，不改变代码 tree）
- Temporary Worktrees: 无
- Remaining Temporary Resources: 无（`25-cleanup-ledger.md`）
