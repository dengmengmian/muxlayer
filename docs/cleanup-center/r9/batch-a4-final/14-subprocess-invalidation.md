# F3.6 子进程失效链与自然复扫 134 进程

## 本轮实现
- ProcessRecord 记录 consumer/phase/reason/program/匿名 project_id(repository_id)/rule_id/cache_status/start_time/elapsed/exit/cancelled/timed_out/spawn_error；`ScanMetrics.process_summary` 输出汇总；详见 04-process-accounting.md。
- Cargo metadata、git ls-files、cargo version 缓存使普通源码/未变化仓库不再重复启动对应子进程。
- 未改变必要安全检查：Git tracked 的 node_modules 检查、Cargo 锁/工具链验证、执行前安全复核均保留。

## 实测（Round 1）
- 真实开发目录首扫 94：cargo 47（metadata 42 + version_env 5）、git 34（git_worktree 23 + git_ls_files 11）、其他 13。
- 真实 HOME 首扫 114：cargo 53、git 48、其他 13。
- 内部盘首扫 115：cargo 53、git 48、其他 14。
- 内部盘自然复扫 52：cargo_metadata 6、git_worktree 34、ecosystem probes 9、其他 3。HOME 自然复扫 2（pkgutil + 无子进程上下文）。
- 历史现象“HOME/内部盘自然复扫 134”本轮未复现为同一数字（不同系统自然变化/模块复用路径不同）；无法据此关闭逐项目失效原因归因。

## 未关闭
- 没有逐项目输出 `input_revision_before/after`、`changed_dependencies`、`invalidation_reason`、`reused/recomputed`、`git_invocations/cargo_invocations`；仍需为 Developer 项目/仓库/工作树建立明确依赖图与可持久化失效 trace。
- 内部盘自然复扫中仍有 `git_worktree` 34 次与 `cargo_metadata` 6 次，未做 worktree 状态缓存或按仓库粒度合并。
- 未回答“测试自身写入 watcher 回环”等全部十问；仅确认本轮基准期间存在系统自然变化（changeset truncated / updated 113/226 等）。
