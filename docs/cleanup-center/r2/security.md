# 安全机制与负控

## 保护分层

- 内置永久保护（系统路径、自身数据、SSH/GPG、Git 元数据、密钥/证书/.env/凭据、AI Agent 数据/指令等）+ 用户保护/排除规则 + 项目/生态语义保护 + 计划复核。永久保护不能被全选/批量/自定义/命令资产绕过。
- 新增：Electron 缓存 leaf 若为 symlink 一律拒绝（只 allowlist 真实目录；canonicalize 仅解析父级）；全局官方命令缓存路径受 policy 保护/排除；Worktree 移除/prune 检查 `is_protected` 与 `is_excluded`、主仓库在授权根；symlink 不跟随递归删除。
- 未知文件/目录/非预期结构保留；候选二进制/用户数据/数据库/验收证据/配置文件保护；不读取敏感正文。

## 计划与执行完整性

- 仅接受候选 ID，后端生成权威计划；前端不能传删除路径；零选择拒绝；父/子/跨类别重复去重或阻止；Worktree 高风险与普通清理禁止混合；计划生成/执行前复核归属、快照、构建锁、工具链/环境/保护规则；过期/已执行/取消的计划不可执行；执行只能缩小；部分失败/取消/中断不伪装成功，逐项落盘。

## 文件系统

- `openat`/`unlinkat(O_NOFOLLOW)` fd-relative 删除；精确树快照（忽略 nlink 比较、不忽略类型/大小/内容身份，按实际 live nlink 记账）；最终目录移除使用 no-replace 语义的极小窗口仍记录为残余 TOCTOU 边界（POSIX/macOS 无跨目录原子“确认身份并删除”接口），不宣称绝对零窗口。

## 外部命令

- 仅官方只读/维护命令白名单；固定 cwd 为 HOME（探针/命令），清除继承环境仅传白名单变量；`GOTOOLCHAIN=local`、`RUSTUP_AUTO_INSTALL=0`、`RUSTUP_NO_UPDATE_CHECK=1`、固定 `RUSTUP_TOOLCHAIN`、`PYTHONSAFEPATH=1`；路径变量必须绝对；超时、输出上限、并发/取消；自有进程组终止（不按进程名杀用户进程）；超时/取消后管道收集有上限；`--force`/`git clean`/`git reset`/`go clean -modcache`/全量 npm cache clean 均禁止。

## 历史与恢复

- SQLite 逐项 Started/Outcome 落盘；异常/崩溃/应用退出将 Running 未完成项标记 Interrupted/RecoveryRequired；启动时不自动重放；崩溃恢复按已落盘明细重算汇总（completed/partial/skipped/failed/freed）；中断结果不计入成功或失败。

## 负控与回归

- 核心 crate 测试覆盖：保护规则/排除/未知文件/符号链接/硬链接/路径穿越/超范围/计划过期/重复提交/取消/部分失败/构建中/锁缺失/工具链变化/Worktree dirty/untracked/ignored/env/secret/locked/detached/unmerged/active/unknown/prune 选择/分支保留/扫描取消/进程超时等。
- 独立审计与修复见 [independent-review.md](independent-review.md) 与 [issue-ledger.md](issue-ledger.md)。
- 真实用户目录仅只读扫描，未执行任何清理、未改仓库/配置/锁文件、未读私人文件正文；首次扫描工具链事件与修复、恢复见 issue-ledger。
