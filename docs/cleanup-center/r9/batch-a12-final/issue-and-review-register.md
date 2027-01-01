# R9 Batch A.1.1 Closure / A.1.2 / A.1.3 / A.1.4 / A.2 — 问题台账

日期：2027-01-01　分支：`cleanup-engine-r9`　起始基线：`c136424`

## 1. 本轮新增缺陷（R9-086～096）

| ID | 严重度 | 根因 | 修复 | 回归证据 | 状态 |
|---|---|---|---|---|---|
| R9-086 | P0 | `EventQueue` 把所有文件事件折叠成父目录并把 `is_dir` 写成 `true`，`DirtyDir.recursive` 直接取该布尔值，普通文件变化被放大为父目录递归子树刷新 | 引入 `EntryKind` / `RefreshIntent`，文件事件折叠为父目录 `RefreshDirectChildren`；只有显式 `RefreshSubtree` 才递归 | `watcher::tests::file_event_folds_to_direct_parent_refresh_not_subtree`；`scenario_21_root_file_event_does_not_rewalk_home_tree`（只刷新 1 个目录、`subtree_refreshes=0`） | FIXED |
| R9-087 | P0 | 同上：HOME 根目录文件变化导致 377,696 目录全部重新枚举 | 同上；真实 HOME 二次扫描目录枚举从 377,708 降到 25–31 个 | 真实 HOME 基准 `evidence/benchmark-summary.json`；`scenario_21` | FIXED |
| R9-088 | P1 | 队列只保存 `BTreeSet<PathBuf>`，丢弃原始事件类型与刷新意图，`take()` 固定写 `WatchEventKind::Other` / `is_dir=true` | 队列保存 `PendingDirty { intent, kind, original_path, cursor }`，批次保留事件动作、原始路径、意图与队列计数 | `watcher::tests::*`（4 个新测试） | FIXED |
| R9-089 | P1 | 路径集合折叠只按 `starts_with` 去重：父目录直接刷新可能吞掉子目录子树意图，父目录子树刷新也缺少明确覆盖关系 | 合并规则显式化：父 `Subtree` 覆盖后代；父 `Direct` 不覆盖后代 `Subtree`；同路径意图取并集；队列容量溢出/`ReconcileScope` 标记丢失连续性 | `watcher::tests::parent_direct_refresh_does_not_swallow_child_subtree_intent`、`parent_subtree_refresh_subsumes_child_hints`；`scenario_22_parent_direct_and_child_subtree_both_apply` | FIXED |
| R9-090 | P1 | 任意增量变化都调用 `compute_accounting_for_scope` 全表读取 `index_file_objects`/`index_directory_entries`（真实 HOME 约 5.8M 行/次） | 普通唯一文件（或非文件对象）变化用受影响对象前后快照 + 条目类型增量更新上一份 `AccountingSummary`；硬链接/克隆/未知分配/负数/非普通对象自动回退全量重算，并记录 `accountingMode` | `incremental_test` 新增 `accounting_mode` 断言（reused / incremental_delta）；全量/增量 parity 26 场景 | FIXED（常见路径；复杂共享对象回退全量） |
| R9-091 | P1 | 任意文件变化触发全部五个业务模块重算，无关变化也重新执行 1306 个项目与 13 条智能规则 | `ChangeSet`（有界、可截断）+ 模块级 `configuration_revision` + `pending_changes` 跨后台事件累积；Large/Dupes/Smart/Developer 仅在受影响时重跑，未受影响缓存 rebase 到新 generation；配置修改只失效对应模块 | `cleanup_r9_a12_incremental_test`：无关文件只重算 Disk；大文件/重复内容/安装包/项目源文件/删除分别只重算对应模块；阈值/保留天数修改只重算对应模块 | FIXED |
| R9-092 | P1 | 每个 Git 仓库调用 `rev-parse` + `worktree list`；每个 Node 项目调用一次 `git ls-files` | 仅主工作树且无 linked worktree 时静态解析 HEAD/ref 并跳过 git 子进程；`git --version` 进程内缓存；`node_modules` Git 跟踪检查按仓库批量一次 `git ls-files`；Spotlight `mdls` 结果 1 小时内复用 | 真实开发目录 571→110 子进程；真实 HOME 643→136；真实内部磁盘 644→137；`main_only_repository_worktree_discovery_uses_no_git_subprocess` | FIXED（目标 <200 达成） |
| R9-093 | P1 | 重复文件内容读取/哈希未接入访问指标；worker 线程丢失 consumer 上下文；旧证据显示 `content_reads=0` | `AccessKind` 增加 sample read / full read / hash / bytes / verification / hash cache；重复抽样与 SHA-256、执行前 `capture_target`/`verify_target`/`verify_duplicate_copy` 接入计数；Developer 线程显式设置 consumer；清单读取接入 `ManifestRead`；补充 `processNames` | `access_metrics_test::content_reads_samples_and_hashes_are_counted_per_consumer`；真实 HOME 基准记录 `contentReads=33`、`contentHashes=23`、`bytesHashed=144,892,484`、`manifestReads=1018` | FIXED |
| R9-094 | P1 | 派生结果“读取版本→校验→后台更新→安装”不在同一临界区；失败/取消会提前清空旧快照 | `CleanupShared.publication_lock`；校验（generation + 配置 revision + 持久索引版本）→ bump → 安装磁盘快照/共享快照在同一临界区完成；锁内不执行扫描/外部进程/大型查询；配置 revision 在锁外读取；后台/显式 refresh 的 bump+clear 同锁；失败/取消保留旧快照 | `cleanup_r9_a11_final_test::protection_and_configuration_revisions_invalidate_cached_inventory`；`cleanup_r9_a11_final_test::production_coordinator...` 与 `cleanup_r9_a12_incremental_test` 全量回归 | FIXED |
| R9-095 | P1 | `InventoryVersion.protection_revision/configuration_revision` 固定为 0，未参与校验/缓存失效 | 填充确定性 revision：保护规则 + 额外保护路径；配置含阈值、保留天数、范围、排除、算法版本、工具环境；按模块拆分配置 revision（Large/Dupes/Smart/Developer），Smart 包含已安装应用集合与运行中应用状态；配置/保护修改不触发全盘重扫 | 同 R9-094 测试；`cleanup_r9_a12_incremental_test::configuration_change_invalidates_only_affected_modules` | FIXED |
| R9-096 | P1 | 增量二次扫描峰值内存高于首次（旧结果与新派生/新模块结果并存，诊断路径集合占内存） | 选择性跳过无关模块减少同时重建；增量 accounting 不再全表流式扫描；仍未消除 Disk/Dev 新旧快照并存的峰值 | 真实 HOME 峰值 930MB→1,099MB（+169MB，旧基线 507MB→898MB +391MB）；真实内部磁盘 1,050MB→1,384MB | PARTIAL（增长收窄，未消除） |

## 2. 继承问题状态

| ID | 问题 | 本轮处理 | 状态 |
|---|---|---|---|
| R9-008 | 首批有效结果延迟 | 真实开发目录 12.2s（原 13.1s），HOME 44.8s（原 69.1s），内部磁盘 72.2s（原 84.9s）；仍 >3s | PARTIAL |
| R9-009 | 扫描范围与真实覆盖一致性 | Inventory 覆盖 Library/隐藏目录；coverage 记录 partial/权限拒绝；未新增“可清理范围 vs 发现范围”新 UI/反向 Top100 报告 | PARTIAL |
| R9-010 | APFS clone 释放量完整验证 | `r9_accounting_test` 4 项通过；克隆/硬链接/稀疏/隔离恢复既有验证保留 | PASS（既有测试回归） |
| R9-012 | 真实增量能力 | 文件级/目录级事件语义 + 增量 accounting + 五模块选择性业务更新 | PASS（夹具与真实基准） |
| R9-013 | 跨业务空间去重 | 跨 scope 硬链接/克隆物理去重保留；同一 plan 内路径去重保留；跨模块候选全局合并仍未完成 | PARTIAL |
| R9-020 | Python/Swift 资产发现和统计 | 既有 inventory source 迁移与测试保持通过；本轮未新增专项改动 | PASS（回归） |
| R9-023 | 整盘扫描覆盖及未知空间 | 真实内部磁盘扫描 3,289,082 文件、739,861 目录、partial 权限拒绝；未分类 Top100 反向清单未新增 | PARTIAL |
| R9-024 | 实际释放与观察值 | `observed_volume_delta_bytes` 与 `cleanable=false` 归零逻辑保留；真实 df 前后矩阵未新增 | PARTIAL |
| R9-025 | 统一空间计量业务语义 | `AccountingSummary` 汇总字段与硬链接/克隆/unknown 口径保留；`eligible/recommended` 业务填充未全局统一 | PARTIAL |
| R9-026 | IPC、分页、首屏恢复 | 索引分页/摘要 IPC 保留；前端 store 增加 skipped 模块视图刷新；首屏恢复未新增真实 UI 验收 | PASS（自动化）/ PARTIAL（真机 UI） |
| R9-027 | 测试环境及跨平台门禁 | 固定 `RUSTC_WRAPPER=`/`CARGO_INCREMENTAL=0` 后 cleanup 全量 231 通过；Windows 仍 BLOCKED | PARTIAL |
| R9-030 | Library、隐藏目录及粗粒度排除 | Inventory 索引真实 Library/隐藏目录；仅排除系统元数据目录；无粗粒度 Library 排除 | PASS（既有实现 + 智能规则测试） |
| R9-035 | 高负载偶发失败 | cleanup 全量/索引全量/Tauri 相关测试通过；未做额外高负载压力复跑 | PASS（本轮回归）/ 未复测压力 |
| R9-036 | 工具链和 pnpm 环境验证 | 使用固定环境跑通 cleanup/index/Tauri；pnpm 多工具链未新增验证 | PARTIAL |
| R9-046 | 5M finish 阶段耗时 | 5M 写入 59.7s、finish 15.96s（此前 finish 35.6s）；总耗时仍高于 ≤40s 目标 | PARTIAL |
| R9-047 | 索引空间 ~306MB/百万条 | 5M DB 1.54GB（约 308MB/M），未达 ≤150MiB/M | FAIL |
| R9-048 | 业务模块未消费增量变化集合 | `ChangeSet` + 模块级失效/复用已接入生产协调器，五模块增量/全量 parity 通过 | FIXED |
| R9-049 | 首次全盘扫描无中间结果 | 仍等待索引提交后派生 Disk；首批结果未达 ≤3s | FAIL |
| R9-050 | 大库深层损坏自动恢复钩子 | 仍仅结构检查 + 损坏移开重建；深层页损坏依赖查询暴露 | OPEN |
| R9-063 | 5M 崩溃恢复验证不完整 | 5M synthetic 重新实跑：崩溃子进程退出码 99，重开 `verify_healthy` 通过，旧 generation 完整保留，恢复 0.96ms | PASS |
| R9-064 | 崩溃测试退出原因验证 | 子进程强制 `process::exit(99)`，父进程断言退出码 `Some(99)` 后才验证恢复 | PASS |
| R9-065 | 开发扫描性能 | 真实开发目录 18.4s（原 23.09s）；dev 模块 6.4s（≤15s）；子进程 110（<200） | PASS（分析模块）/ PARTIAL（总耗时） |
| R9-066 | Desktop 实际耗时 | 真实 GUI 未执行；以生产协调器 headless 计时为准 | PARTIAL / 未验证 GUI |
| R9-071 / R9-074 | 发布一致性剩余竞态 / 实际 Inventory 版本绑定 | 发布临界区 + 配置 revision + 持久索引版本复核；回归通过 | FIXED |
| R9-075～085 | 上轮修复 | 全部回归通过（cleanup 231 / index 62 / Tauri cleanup 30） | CLOSED（回归） |

## 3. 独立复审结论（本轮）

- 复审对象：集成后工作树（发布锁、事件队列、增量 accounting、ChangeSet、模块 revision、Git 优化）。
- 结论：**无 P0**；发现并修复 1 个回归（Smart 独立入口因 apps 签名 revision 在扫描中途变化被误判版本变化），已通过 `cleanup_r9_a11_final_test` 回归。
- 剩余风险：
  1. 增量 accounting 快速路径对硬链接/克隆/未知分配回退全量，属于有界保守行为，非静默近似。
  2. 选择性业务复用在 `ChangeSet` 截断、子树删除、目录重命名时自动回退全量重算。
  3. 旧 Disk/Dev 快照与新结果并存导致峰值内存仍上升（R9-096）。
  4. 真实 Desktop GUI、Windows 真机、5M 索引空间目标仍未达成。
