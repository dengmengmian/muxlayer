# R2.3 F6 — 主线收尾、遗留清理与最终关闭

## 主线状态

- 最终 main：`467d363ecd8a5879f63dbd196919f69e2b00927b` / tree `c23c8cc65aa955b698139ad6292b02f019376c80`（F5 fast-forward 结果）；其后 main 上追加本次 docs-only 收尾提交，产品源码/构建输入不变。
- 已验证候选 `c3f85d8041d117239d104efe7627901195656be4` 是 main 祖先；`467d363` 相对候选仅 `docs/` 变化；`8d41582` 起点的其他任务成果完整保留。
- 开发分支 `cleanup-center-r2-3` 已用 `git branch -d cleanup-center-r2-3` 删除（提示 `Deleted branch cleanup-center-r2-3 (was 467d363)`），删除前确认 `git merge-base --is-ancestor cleanup-center-r2-3 main` 成功且当前位于 main。
- `git worktree list --porcelain` 仅剩主工作树 `main`；本轮未创建持久开发 Worktree，无本轮 Worktree 遗留。
- 未 push、未创建 PR/Tag/Release、未替换 `/Applications/MuxLayer.app`、未修改正式配置/数据库。

## 临时资源清理（仅本轮创建物）

证据：`docs/dev/cleanup-center-r2-3/evidence/final/cleanup/temp-cleanup.json`（本地忽略）。

| 项 | 结果 |
|---|---|
| 隔离 lab | `/tmp/muxlayer-cleanup-center-r2-3-final-20261229-a`（canonical `/private/tmp/...`，校验为本轮命名后删除）；清理前 66,892 个文件、逻辑大小 1,522,073,432 B（1.42 GiB） |
| 磁盘回收 | `df` 可用空间 145,419,087,872 B → 146,991,239,168 B，实际增加 1,572,151,296 B（1,499.3 MiB，约 1.46 GiB；与逻辑大小的差值属 APFS 分配/压缩与文件系统统计口径） |
| 本轮小临时文件 | 28 个 `/tmp` 标识/日志文件删除（`/tmp/r23-lab-root.txt`、run-id、构建/测试日志等本轮明确创建物） |
| 测试进程 | 主应用冒烟退出后 `alive=no`；检查发现 F3 Release 阶段孤立的 lab `agentgate-serve`（PID 75501，命令行指向已删除 lab 的 `f3-release-home`）已 `kill -TERM`，随后确认进程消失；复查无 `/tmp/muxlayer-cleanup*` 或 `cleanup-r23-final` 引用进程；未触碰正式用户 `~/.muxlayer/bin/agentgate-serve` |
| 最终目录复查 | `/tmp/muxlayer-cleanup-center-r2-3-final-*` 已不存在；`git status` 干净；无本轮残留端口/服务/锁 |
| 保留产物 | 最终 debug `.app`（`src-tauri/target/debug/bundle/macos/MuxLayer.app`，169 MiB，SHA `d7578855…`）；Release 性能 `.app`（`src-tauri/target/release/bundle/macos/MuxLayer.app`，51 MiB，SHA `a8aa9058…`）；脱敏/本地忽略证据（约 66 MiB，含截图与原始日志）；工具脚本在 gitignored `docs/dev/cleanup-center-r2-3/tools/` |

未删除用户真实 `~/Develop/app/` 中任何内容、用户工具链/缓存、正式数据库/配置、其他 Agent 资源或未知 `/tmp` 目录。

## 最终状态

```text
R2_3_LOCAL_MAIN_INTEGRATION = PASS
R2_3_POST_INTEGRATION_VALIDATION = PASS
R2_3_TEMPORARY_CLEANUP = PASS

R2_3_DAILY_USE_READINESS = PASS
R2_3_OVERALL_CLOSURE = PASS
DEVELOPER_CLEANUP_MODULE_CLOSURE = CLOSED
R3_IMPLEMENTATION_READINESS = READY
OVERALL_RELEASE_READINESS = NOT_READY

LONG_RUNNING_STABILITY = DEFERRED_BY_USER
LONG_RUNNING_STABILITY_BLOCKS_INTEGRATION = NO
LONG_RUNNING_STABILITY_BLOCKS_MODULE_CLOSURE = NO
```

完整逐项门禁与证据位置见 [final-gates.md](final-gates.md)；剩余边界见 [known-limitations.md](known-limitations.md)；候选/二进制身份见 [final-candidate.md](final-candidate.md)；主线复验见 [integration.md](integration.md)。