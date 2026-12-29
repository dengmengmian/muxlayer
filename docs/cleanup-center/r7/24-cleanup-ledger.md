# R7 资源与清理账本

## 1. 本轮创建的资源

| 资源 | 路径/标识 | 归属 | 处置 |
|---|---|---|---|
| 隔离 worktree | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer-cleanup-r7` | 本轮（未合入） | **保留**（分支未合入，需继续验收） |
| 本地分支 | `feature/cleanup-center-r7` | 本轮 | **保留**（未合入，不删除） |
| 验收工具（长期价值） | `scripts/cleanup-acceptance/`（39 文件，含 Swift 源） | 本轮 | **保留并提交 Git** |
| 开发账本 | `docs/dev/cleanup-center-r7/`（gitignored） | 本轮 | 保留在 worktree（不提交） |
| 参考历史资料 | worktree `docs/dev/cleanup-r3-final`、`docs/dev/cleanup-center-r2-3/tools` | 历史复制 | 保留（gitignored） |
| 构建隔离 bundle id | `com.mengmian.agentgate.cleanup-r7-acceptance` | 本轮验收 | 测试产物清理；不触碰正式 ID |
| 测试 WebKit/Caches/AppSupport | `~/Library/{WebKit,Caches,Application Support}/com.mengmian.agentgate.cleanup-r7-acceptance`、Preferences/HTTPStorages/SavedState 同名 | 本轮测试 ID | 真实全盘脚本结束时已清理；再核查清理 |
| `/private/tmp/muxlayer-cleanup-r7-lab` | Scope 验收 lab | 本轮 | 清理（截图已复制到 docs/evidence；结果摘要见 evidence JSON） |
| `/private/tmp/muxlayer-cleanup-r7-mem` | Memory 验收 lab | 本轮 | 清理 |
| `/private/tmp/muxlayer-cleanup-r7-memprobe`、`-memprobe2`、`-smoke` | 早期内存复现/冒烟 lab | 本轮 | 清理 |
| `/private/tmp/muxlayer-cleanup-r7-perf30` | 30k 性能 lab（数据集/日志） | 本轮 | 清理（含大 fixture；恢复权限后精确删除） |
| `/private/tmp/muxlayer-cleanup-r7-real`、`-real2`、`-real3`、`-real4` | 真实全盘验收 lab | 本轮 | 清理（仅保留 results 摘要到 docs） |
| `/private/tmp/muxlayer-cleanup-r7-final-perf-rel` | 最终 Release perf 失败启动 lab | 本轮 | 清理（无数据集） |
| `/private/tmp/muxlayer-r7-audit-a..f`（实际 a,b,c,d,f） | 6 个只读审计 subagent 临时输出 | 本轮 | 清理（仅只读分析记录，不保留私人内容） |
| `/private/tmp/r7_scope_run*.log`、`/private/tmp/r7_real_debug*.log`、`/tmp/r7_*.log`、`/tmp/r7_screen.png` | 本轮日志/锁屏截图（含用户头像，不可保留） | 本轮 | 清理 |
| `/private/tmp/muxlayer-cleanup-r3-final-*` 等历史目录 | 历史 R3–Final 可能残留 | 非本轮 | **不清理**（来源/归属非本轮；不凭通配符批量删） |
| pid 22110 旧 R3 `agentgate-serve` 等 | 历史进程 | 非本轮 | **不杀**（非本轮创建，来源不明确） |

## 2. 清理规则遵守

- 不按通配符批量删除 `/tmp`；逐项精确路径 + 归属核对。
- 不清理正式用户数据/项目/缓存、其他任务临时目录、未合入分支/worktree、验收工具、正式文档/证据。
- 本轮锁屏截图 `/private/tmp/r7_screen.png` 含用户桌面/头像，立即删除且**未**提交 Git。
- 真实全盘大文件/重复/智能清理截图可能含私人文件名，**未**提交 Git。
- 构建输出 `src-tauri/target/` 保留在未合入 worktree 内，便于解锁后继续复验；不属于 `/tmp` 测试资源。

## 3. 执行结果

清理动作在执行后于 `docs/dev/cleanup-center-r7/cleanup-ledger.md` 记录精确命令与结果；正式结论：

- 测试专用 WebKit/Caches/AppSupport/Preferences/HTTPStorages/SavedState（仅 `com.mengmian.agentgate.cleanup-r7-acceptance`）已清理；正式 `com.mengmian.agentgate` 路径始终 0 变化；
- 本轮创建的 `/private/tmp/muxlayer-cleanup-r7-*`、`/private/tmp/muxlayer-r7-audit-*` 与本轮日志精确清理；
- 未发现残留本轮测试进程（MuxLayer 测试构建）；
- 因未合入，worktree 与分支按要求保留；`WORKTREE_AND_ARTIFACT_CLEANUP = PARTIAL`（临时资源已清，worktree/分支按未合入规则保留）。
