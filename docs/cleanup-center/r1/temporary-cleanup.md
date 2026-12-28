# 本轮临时遗留清理记录

清理前确认所有对象均由本轮创建（lab 内 `LAB_MARKER`：`created=2026-12-28T10:58:26Z owner=MuxLayer-Cleanup-R1-Lab`），且证据已归档到 `docs/dev/cleanup-center-r1/evidence/`（71 张截图 + final/23 张 + 日志）、代码与文档已提交并 ff 合入 main、开发 Worktree 无未提交内容。

| 对象 | 清理前 | 处置 | 清理后确认 |
|---|---|---|---|
| 隔离 debug app 进程 | PID 10565（lab app） | kill，确认 0 个残留进程 | `ps/grep` 0 |
| `/tmp/muxlayer-cleanup-center-r1-lab`（fixture、FIDO、perf harness、app 副本、截图原文件、AX 工具） | 762 MB（含 perf10k/perf100k/bigfiles、取消测试 slow、_bulk、web/git lab） | 证据复制完成后 `rm -rf` | `NO_TMP_LAB` |
| `/tmp/muxlayer-cleanup-r1-lab`（早期 T1–T4 Cargo/Git 实验） | 12 MB | `rm -rf` | `NO_TMP_LAB` |
| `~/Library/Application Support/com.mengmian.agentgate.cleanup-r1-lab`（隔离 SQLite/配置/clipboard/network/session-host device id） | 281 MB（agentgate.db 等） | 停止 app 后 `rm -rf` | `NO_LAB_PROFILE` |
| 本轮创建的 Worktree `MuxLayer-cleanup-center-r1` | 含 node_modules、忽略构建产物，`git status --porcelain` 0 | `git worktree remove --force`（仅本轮创建、已提交/合入） | `git worktree list` 仅剩 main |
| 本地开发分支 `cleanup-center-r1` | 已 ff 合入 main（`git branch --merged main` 包含） | `git branch -d cleanup-center-r1`（非强制删除） | 分支列表仅 `main` |
| 本轮 AX 工具崩溃日志 `~/Library/Logs/DiagnosticReports/axdo-2026-12-28-190629.ips` | 1 个 ips | `rm -f` | 已删除 |
| 1M perf fixture（3.8 GB） | 测量后立即清理 | `rm -rf`（仅 lab 路径） | 释放，df 正常 |
| 临时评估 `clean-target` | 未创建（最终候选复用共享 target；未做 fresh-cache 构建） | N/A | — |

## 保留项（非临时垃圾）

- `docs/dev/cleanup-center-r1/`（本地忽略的 27 篇交付文档 + 40 MB 证据）与 R0/R0.1 原始设计目录（未改动）。
- 被跟踪的 `docs/cleanup-center/`（R0/R0.1 正式设计+原型源码+R1 摘要，已提交）。
- `src-tauri/target/debug/bundle/macos/MuxLayer.app`（最终候选 debug app，SHA-256 `7fb5842722d5dd7bc1b3c860577007ff3440bd204b6fcab70cdeb4075655363b`，未删除）。
- 用户在 main 的 22 个并发未提交修改文件（非本轮，原样保留，未暂存/未提交/未回退）。
- 其他任务/用户原有文件、正式安装、正式用户数据、系统权限/网络均未触碰。

## 最终工作区

- main HEAD `73018843313012d4c8e1dac5c955e64aa2a7a234`，tree `792814520b07d4c8e73e4a2c6673c9e0345d335a`。
- 主工作区 `git status --porcelain` 仅显示上述 22 个与本轮无关的并发修改（与集成前一致、内容未被覆盖）；本轮新增/修改文件全部与 HEAD 一致。
- 未 `git push`、未创建 PR、未打 Tag、未发布 Release、未替换本机正式安装版本。
