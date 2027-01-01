# R9 Batch A.1 — Current Status

- Branch: `cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- Start HEAD: `d3bcf74724a908de9417da511b1a8c757d960637` / tree `403b0252de5fbd725050ae3b1d55b5877fc57c11`
- Reference main: `4fba70c29c27c1b476a95e11fd196b1e4e165f02`（未修改）
- 状态：**Batch A.1 实现与自动化验收完成，部分目标未达，跨平台运行时与真实 Desktop 未执行**。

## 本批次已完成

1. **缺陷修复（R9-037～045 + 遗留）**
   - R9-037：协调器不再由索引完成后串行驱动旧模块；disk/dev/smart 并发启动，large/dupes 在 disk 快照就绪后启动；无变化扫描命中 `incremental + 无差异 + 模块缓存可用` 时直接复用，全部模块标记 `skipped` 跳过重建。
   - R9-038：`ResolvedScope.exclusions` 完整传入索引全量/增量构建、watcher 过滤、监视线程、disk/large/dupes；dev/smart 通过 `start_scan_with_resolved` / `start_smart_scan_scoped` 绑定同一解析范围与排除集合。
   - R9-039：后端 `partial` 保留为 `partial`（前端新增 `partial` 状态，永不提升为 `completed`）；覆盖不完整（permission denied / walker 级错误）也返回 `partial`。
   - R9-040：每次全量构建生成真实 `CoverageRecord`（根、计数、错误分类、排除数、覆盖率状态、部分原因、有限错误样本、`uniqueFileObjects` 回填）并持久化到 `index_generations.coverage_json`。
   - R9-041：索引 `ChannelSink.record_error` 按 `PermissionDenied / NotFound / Other` 分类计数并保存有限样本，合并进 coverage；walker 级错误兜底标记 partial。
   - R9-042：多 scope 汇总使用 `query::canonical_scopes` 取最外层根，嵌套 scope 不参与全局合计（`includedInTotal=false`），同一 resolved scope 内嵌套根在构建前折叠。
   - R9-043：新增 `WindowsChangeWatcher`（`ReadDirectoryChangesW` 路径事件 + USN Journal 连续性校验，journal id 变化 / wrap / 溢出 → `lost_continuity` → 全量校准），协调器在 `cfg(target_os = "windows")` 下实际接线。**仅源码与设计验证，Windows 交叉编译含 bundled SQLite 受限于本机交叉 C 工具链，真机运行 BLOCKED。**
   - R9-044：watcher 不可用时 `ensure_watcher` 记录 `watch_available=false`，同步强制全量重建并上报 `watcherUnavailable`；监视线程跳过不可用 watcher；不再把“无事件”当作“无变化”。
   - R9-045：前端在协调器轮询中按模块状态流式刷新：索引 generation 发布即刷新概览；某模块变为 `done` 立即刷新对应视图，无需等待全部模块结束。
   - 遗留：`BuildReport.elapsed_ms` 从 `begin()` 起算覆盖整个构建；`partial`/`skipped` 状态贯穿前后端；Windows `nlink_known=false` 语义沿用上轮保守修正（真机批量方案未验证）。
2. **SQLite 持久索引性能与崩溃恢复重构**
   - Schema v2：删除 10 个未使用/冗余二级索引；仅保留查询实际使用的最小集合。
   - Schema v3：`index_scopes.storage_key`，全量重建写入 staging key，完成后单行切换存储键原子发布，旧 generation 在发布前始终可读。
   - 分块提交（每 100k 条 COMMIT + WAL 自动 checkpoint，WAL 峰值 ≈ 22 MB，与规模无关）。
   - 初次空库构建延迟创建二级索引；预编译语句复用；目录解析 last-parent 快路径与有界缓存；扁平 entry INSERT。
   - 崩溃恢复改为结构探测（O(1)）+ 需要时显式 `verify_healthy_deep()`，避免 1.5 GB 索引每次启动全页 quick_check。
3. **统一协调器可观测性**：`UnifiedStatus` 新增 `scopeFingerprint / watcherUnavailable / watcherError / coverage / metrics / cancelRequested`；metrics 记录索引耗时、枚举目录数、观察条目/唯一文件、回填与降级计数、索引大小、外部子进程增量计数、各阶段耗时。
4. **Windows 验收包补齐**：`scripts/cleanup-engine-audit/windows/` 增加 `_common.ps1`、`inventory-validation.ps1`、`index-validation.ps1`、`incremental-validation.ps1`、`coverage-validation.ps1`、`benchmark.ps1`、`desktop-validation.md`、`README.md`。

## 未完成 / 未达目标（如实）

| 项 | 状态 | 说明 |
|---|---|---|
| 单次全盘基础枚举 (≤1.2×) | **FAIL** | 索引原生枚举 1 次 + disk `read_dir` 1 次 + dev discovery/sizing + smart 规则遍历仍各自遍历；未派生自统一 Inventory。 |
| 增量传播到全部业务模块 | **PARTIAL** | 无变化场景直接复用模块结果；有变化时索引增量更新，但模块仍各自重扫（未实现按变化集合局部更新模块结果）。 |
| 5M 索引写入 ≤40s | **FAIL** | 见 `19-real-performance-benchmarks.md`。 |
| 每百万条索引空间 ≤150MiB | **FAIL** | 约 306MB/百万条（较基线 417MB 降低 27%）。 |
| 5M 崩溃恢复 ≤5s | 见基准 | 分块+staging+快速结构校验后重测（详见 19）。 |
| HOME 开发扫描 ≤15s / 子进程 <200 | **FAIL** | 本批次未重构 Git/工具探针调用批处理，沿用 Batch A 的 39.91s / 555 子进程水平。 |
| 首批有效结果 ≤3s | **PARTIAL** | 模块完成后流式刷新已实现；首次全盘索引构建完成前没有持久化中间结果，真实 Desktop 未测。 |
| Windows 真机运行 / 索引交叉编译 | **BLOCKED** | 无 Windows 主机；`muxlayer-index --target x86_64-pc-windows-msvc` 在 bundled SQLite 交叉 C 编译处缺少 MSVC 头文件（见平台矩阵）。 |
| 真实 Desktop D01–D30 | **NOT_EXECUTED** | 未启动真实 Tauri GUI 会话；仅完成编译、前端测试与状态映射验证。 |
| 独立复审 | 见 `22-independent-review.md` | 独立子代理复审 + 修复记录。 |
