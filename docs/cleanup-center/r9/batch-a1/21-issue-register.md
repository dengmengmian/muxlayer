# 21 问题台账（R9-037 ~ R9-050）

## 输入缺陷（Batch A 补充评审）

| ID | 级别 | 状态 | 处理与证据 |
|---|---|---|---|
| R9-037 | P0 | PARTIAL | 协调器改为并发模块 + 无变化快速复用（全部 skipped）；不再由索引完成后串行驱动旧任务。但 disk/dev/smart 仍未从统一 Inventory 派生，基础枚举 2×+。见 01/05。 |
| R9-038 | P0 | FIXED | 排除贯穿索引全量/增量/watcher 过滤/监视线程/disk/large/dupes/dev/smart。测试：`exclusions_apply_to_full_and_incremental_index_sync`、`excluded_paths_are_not_indexed...`。 |
| R9-039 | P0 | FIXED | 后端 partial（含 coverage partial）原样映射前端 `partial`，不提升 completed；测试 `keeps backend partial state...`。 |
| R9-040 | P1 | FIXED | 真实 `CoverageRecord` 同事务落库；测试 `full_build_stores_real_coverage_and_records_errors` + Tauri coverage 断言。 |
| R9-041 | P1 | FIXED | `ChannelSink.record_error` 分类计数/样本；walker 级错误兜底 partial。 |
| R9-042 | P0→P1 | FIXED（范围重叠） | `canonical_scopes` + `outermost_roots` + `includedInTotal`；跨 scope 同 inode 物理去重仍遗留。 |
| R9-043 | P0 | PARTIAL | `WindowsChangeWatcher` + 协调器 cfg(windows) 接线完成源码；无 Windows 编译（bundled SQLite 交叉工具链）与真机运行。 |
| R9-044 | P0 | FIXED | watcher 不可用 → 强制全量 + `watcherUnavailable`；监视线程跳过不可用 watcher。 |
| R9-045 | P1 | FIXED（前端机制） | 索引 generation 就绪刷新概览，模块 done 即时刷新对应视图；真实 Desktop 首结果时延未实测。 |

## 遗留项处理

| 项 | 状态 | 说明 |
|---|---|---|
| `BuildReport.elapsed_ms` 仅部分阶段 | FIXED | 从 `begin()` 起算覆盖 ingest+finish |
| Windows `nlink_known=false` 保守语义/批量确认 | PARTIAL | 沿用上轮保守语义（不虚增可回收、不合并未知身份）；批量原生获取未实现/未真机验证 |
| 索引测试数量统计不一致 | FIXED | 统一统计：cleanup 228；index 46（lib 4 + incremental 24 + index 18）；Tauri 5；frontend cleanup 66 |
| 偶发测试失败 | 本轮到目前未复现 | 需在后续 CI 观察 |
| R9-035 / R9-036 剩余状态 | 未改变 | 不在本批次范围，仍按 Batch A 记录（Windows 破坏性能力关闭、跨模块候选去重未完成） |

## 新发现问题

| ID | 级别 | 问题 | 状态 |
|---|---|---|---|
| R9-046 | P1 | 5M 构建 finish 阶段 35.6 s（延迟索引构建+Accounting 非线性放大），写入总耗时 76.4 s 未达 ≤40 s | OPEN（需 schema 整数化/并行索引构建） |
| R9-047 | P1 | 索引空间 ~306 MB/百万条，未达 ≤150 MiB 目标 | OPEN（scope_id/列压缩计划） |
| R9-048 | P1 | 业务模块未消费增量变化集合（I35–I39 FAIL） | OPEN（A.2 主项） |
| R9-049 | P1 | 首次全盘扫描在索引提交前无可展示中间结果（首批结果 ≤3s 未达） | OPEN |
| R9-050 | P2 | `verify_healthy` 对大库不再做全页 quick_check，深层损坏依赖查询时暴露；需补充自动损坏恢复钩子与 `verify_healthy_deep` 维护入口 | OPEN（已保留 deep API 与 reset） |


## 独立复审新增发现（R9-051 起）

| ID | 级别 | 问题 | 状态 |
|---|---|---|---|
| R9-051 | P0 | Windows watcher 轮询间隙/USN cursor 推进/跨重启空增量/连续性不可证明 | FIXED（源码，未编译/未运行） |
| R9-052 | P1 | staging 重建后增量根身份校验与 `table_exists_dir` 使用错误 scope key | FIXED + 回归测试 |
| R9-053 | P1 | 无变化快速路径与增量不可读目录把 partial 报成 complete | FIXED + 回归测试 |
| R9-054 | P1 | `dev_roots` 覆盖协调器 resolved scope/排除 | FIXED（代码） |
| R9-055 | P2 | 残留孤儿/半成品 scope 可见性、嵌套 scope 清理 | FIXED（staging 取消残留延迟至下次构建清理） |
| R9-056 | P2 | 健康检查过弱、缺索引自愈、`coverage_json` 可被调用方伪造 | FIXED（运行期深层损坏自动重建仍 OPEN=R9-050） |
| R9-057 | P2 | 指标误用、watcher 失败不重试、single-flight 竞态、staging key 碰撞 | FIXED |
| R9-058 | P3 | 测试空转证明与 Windows 脚本说明夸大 | FIXED |
