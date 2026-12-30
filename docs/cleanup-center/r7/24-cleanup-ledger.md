# R7 资源与清理账本

## 1. 本轮创建/保留的资源

| 资源 | 路径/标识 | 归属 | 当前处置 |
|---|---|---|---|
| 隔离 worktree | `$HOME/Develop/app/dengmengmian/MuxLayer-cleanup-r7` | 本轮（feature 分支） | 合入 main 并复验后清理 |
| 本地分支 | `feature/cleanup-center-r7` | 本轮 | 合入 main 后 `git branch -d`（不 force） |
| 验收脚本（长期资产） | `scripts/cleanup-acceptance/`（含模板/工具/场景/verify） | 本轮 | **保留并提交 Git** |
| 开发账本 | `docs/dev/cleanup-center-r7/`（gitignored） | 本轮 | 保留（不提交）；worktree 删除前按需转存/保留在 gitignored 副本 |
| 历史参考资料 | `docs/dev/cleanup-r3-final`、`docs/dev/cleanup-center-r2-3/tools` | 历史复制 | 保留（gitignored） |
| 隔离 bundle id | `com.mengmian.agentgate.cleanup-r7-acceptance` | 本轮验收 | 仅清理该 test-ID 的 WebKit/Caches/Preferences/HTTPStorages/SavedState/AppSupport；不触碰正式 ID |
| 测试 Lab | `/private/tmp/muxlayer-cleanup-center-r2-3-r7-final-{dbg5,rel}`、`/private/tmp/muxlayer-cleanup-r3-final-r7final-{dbg5,dbg6,r7dbg3,r7rel2,rel3}`、`/private/tmp/muxlayer-cleanup-r3-final-unified-{dbg,rel}`、`/private/tmp/muxlayer-cleanup-r7-lab` | 本轮验收（最终证据原始 Lab） | 证据已脱敏汇总到 `docs/cleanup-center/r7/evidence/`；合入/复验后精确清理（先 chmod 解锁权限受限目录） |
| 本轮日志/临时文件 | `/private/tmp/build_unified*.log`、`/private/tmp/final_dbg_*`、`/private/tmp/final_rel_*`、`/private/tmp/final_evidence_manifest.json` 等 | 本轮 | 合入/复验后清理；不全局清理其它会话 `/private/tmp/muxlayer-t-*` 等 |
| 本轮进程 | worktree/统一 lab 内 `agentgate-serve`（如 84482）、`caffeinate`（如 45383 等经核实由本轮启动） | 本轮 | 停止；不杀其它并行任务进程（global agentgate-serve 82901、vite 73461 等、main worktree prod 等） |
| 正式已安装应用 | `/Applications/MuxLayer.app`（SHA-256 前缀 6cddc514da769914） | 用户 | 不替换、不修改 |
| 其它任务资源 | `MuxLayer-agent-gateway-r1` worktree/branch、`MuxLayer-agent-gateway-r0`、全局服务进程、其他 lab | 非本轮 | 不清理/不杀 |

## 2. 清理规则
- 只按精确路径/归属删除，不用通配符批量清 `/tmp` 或全局缓存。
- 保留 tracked 产品源码、可复用验收脚本/fixture/测试、正式文档、最终门禁、脱敏证据、限制清单、性能基线与集成记录。
- 清理前确认全部提交已被 main 包含、无未提交修改、无独立未合并成果、非其他并行任务。
- 清理后记录 `git status`/`git branch`/`git worktree list`、进程与 test-ID 产物核对、`/Applications/MuxLayer.app` 与生产 DB/WebKit 未变。

## 3. 执行结果
待 Phase 16 完成后填入精确删除列表与最终状态（`WORKTREE_CLEANUP=PASS`、`ARTIFACT_CLEANUP=PASS`）；当前为 PENDING。
