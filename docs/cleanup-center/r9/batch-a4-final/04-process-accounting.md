# F1-03 外部进程计量与预热成本转移

## 结论
建立了统一的、隐私安全的结构化外部命令记录（经 `proc::run_command*` 唯一入口），覆盖 program basename、consumer、phase、reason、匿名 project/repository/rule id、cache status、起止时间、耗时、退出码、取消/超时/spawn 错误；不记录参数、环境变量值或用户路径。扫描路径的 codesign/mdls 已移除，进程数真实下降。

## 实现
- `crates/muxlayer-cleanup/src/proc.rs`
  - `ProcessContext` / `ProcessRecord` / `ProcessProgramSummary` / `ProcessSummary` / `ProcessContextGuard`。
  - `capture_context`、`set_process_context`、`with_process_context`、`with_process_fields`、`with_reason`、`anonymous_id`、`process_records_snapshot`、`process_summary`、`reset_process_records`。
  - 每次 `run_command_cancellable` 记录一条完整 start/end 记录（有界 4096 条环形队列）；spawn 失败也记录；`commands_executed` 单调计数保持兼容。
- 上下文传播：`ScanConsumerGuard` 增加，`app::parallel_map`、扫描 Rust/sizing/analysis worker、apps mdls worker、startup launchctl worker 均继承调用线程 consumer/process context；`worktree::run_git_c` 不再覆盖调用方 reason。
- 调用点 reason：`cargo_metadata`（带匿名 project_id）、`cargo_version` / `cargo_version_env`、`codesign_signature`、`codesign_entitlements`、`codesign_startup`、`mdls_last_used`、`pkgutil_receipts`、`launchctl_list_gui`、`launchctl_print_system`、`os_version`、`git_worktree`（带匿名 repository_id）、`git_ls_files`、`ecosystem_probe:<tool>:<subcommand>`、`cleanup_command`（带匿名 project/candidate id 与 rule）。
- `ScanMetrics.process_summary` 输出本次扫描的程序/阶段/原因汇总；benchmark JSON 已带 `process_summary`。
- 测试 `crates/muxlayer-cleanup/tests/process_trace_test.rs`：验证 4 类记录（成功/超时/非零退出/spawn 失败）、上下文全字段、耗时、程序 basename、序列化结果不包含参数/环境值/路径。

## 真实观测（Release，单轮样本）
| 场景 | 总进程数 | 程序分布 | 说明 |
|---|---:|---|---|
| 真实开发目录首扫 | 94 | cargo 47 / git 34 / go 2 / python3 2 / uv 2 / npm 1 / pnpm 1 / yarn 1 / mount 3 / pkgutil 1 | 原因：cargo_metadata 42、cargo_version_env 5、git_ls_files 11、git_worktree 23、pkgutil_receipts 1、ecosystem probes 9、其他上下文 3 |
| 真实 HOME 首扫 | 114 | cargo 53 / git 48 / 其他 13 | 原因：cargo_metadata 48、cargo_version_env 5、git_ls_files 13、git_worktree 35、pkgutil 1、其他 12 |
| 真实内部盘首扫 | 115 | cargo 53 / git 48 / 其他 14 | 同上 + mount |
| 真实 HOME 自然复扫 | 2 | pkgutil 1 / 无子进程上下文 1 | dev/large 复用，dupes/smart 仅内存派生 |
| 真实内部盘自然复扫 | 52 | cargo_metadata 6 / git_worktree 34 / 其他 12 | dev 重新分析 6 个受影响项目；其余模块内存派生 |

## 未关闭
- 历史“自然复扫 134 进程”未在同一测试脚本下完全复现；本轮内部盘自然复扫仍有 52 个（6 cargo metadata + 34 git worktree），尚未做到逐项目失效原因持久化 trace（ProcessRecord 目前只有匿名 id 与 reason，未落盘每个 project 的 input_revision/reused 字段）。
- 只统计由清理中心自有 bounded runner 创建的直接子进程；工具内部再派生的孙进程由各自工具负责，未额外枚举。
- 应用首次轻量发现仍会调用一次 `pkgutil --pkgs`（用于来源识别），已计入并通过 reason 区分。
