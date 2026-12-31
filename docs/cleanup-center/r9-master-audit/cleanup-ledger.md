# R9 资源清理台账

清理时间：2026-12-31。本轮只新增审计文档与 `scripts/cleanup-engine-audit/`，未修改 `src-tauri/`、`crates/`、前端或任何生产配置；未 commit/push/tag/release。

## 已删除（临时/可重建）

| 路径 | 内容 | 处理 |
|---|---|---|
| `/private/tmp/muxlayer-r9-fixtures`（~338 MB） | 扫描/误判/重复/隔离实验夹具（bench、fp、dupes、quarantine-lab/store、rust-scan-test 等） | 已删除；`make_fixtures.py` / `make_false_positive_fixtures.py` 可重建 |
| `/private/tmp/muxlayer-r9-external`（~148 MB） | 8 个外部项目浅克隆 + 2DriveScan tarball（dua/2DriveScan/Mole/czkawka/Pearcleaner/WinDirStat/BCU/BleachBit） | 已删除；版本/Commit 记录在 03/04 号文档 |
| `/private/tmp/muxlayer-r9-results`（~2.1 MB） | 原始扫描 JSON、原始日志、含真实路径的样本、测试日志 | 已删除；脱敏汇总保留到 `scripts/cleanup-engine-audit/results/r9-summary.json` |
| `scripts/cleanup-engine-audit/{bench-muxlayer,macos-native-scanner,windows-native-scanner}/target`（~276 MB） | 本轮构建的 release/debug 产物 | 已删除；按 README `cargo build --release` 可重建 |
| 测试过程中创建的临时夹具目录（`TempDir`） | 自动化测试临时目录 | 测试进程退出自动清理 |
| 后台进程 | bench-muxlayer / native scanner / cargo test | 全部已结束，无残留进程 |

## 保留（仓库新增，未提交）

| 路径 | 内容 |
|---|---|
| `docs/cleanup-center/r9-master-audit/00–30*.md` + `R9-MASTER-AUDIT-CONSOLIDATED.md` + 本台账 | 正式审计文档（无真实用户文件路径/用户名，汇总数字/证据/设计） |
| `scripts/cleanup-engine-audit/README.md`、`make_fixtures.py`、`make_false_positive_fixtures.py`、`run_real_benchmarks.sh` | 可复验脚本（默认使用 `$HOME`，不硬编码个人路径） |
| `scripts/cleanup-engine-audit/macos-native-scanner/`、`bench-muxlayer/`、`windows-native-scanner/` | 独立 PoC 源码 + Cargo.toml/lock（无 target） |
| `scripts/cleanup-engine-audit/windows/acceptance.ps1` | Windows 真机只读验收脚本（未执行） |
| `scripts/cleanup-engine-audit/results/r9-summary.json` | 脱敏基准/审计统计汇总（无路径/无文件内容） |

## 未修改/未执行确认

- `git diff`（tracked 文件）为空；`git status` 仅新增上述未跟踪目录。
- 未删除真实用户文件、未清空真实缓存/隔离区、未卸载真实应用、未改系统权限/工具链/服务。
- 未执行第三方清理脚本或未审计商业工具。
- 未 push / tag / release / 新分支 / worktree。
- 外部项目仅在 `/private/tmp` 浅克隆阅读，未编译运行其清理逻辑。
- 真实 HOME / 整盘扫描均为只读；仅 `/private/tmp` 隔离夹具执行了隔离/恢复/清除实验。

## 已知残留（本地受控、非仓库）

- 无（`/private/tmp/muxlayer-r9*` 已全部删除）。
- 仓库原有 `target/` 等构建目录保持不变（非本轮新增）。
