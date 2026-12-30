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

## 3. 执行结果（2026-12-31 完成）

### 3.1 Git / worktree
- 确认 feature 全部提交已包含在 main（fast-forward `458e5353` → `b0d07ac8`，后续脚本 `17edab9b`）。
- 复制 gitignored 开发账本 `docs/dev/cleanup-center-r7` 到 main worktree（未提交，保留）；删除已合并 worktree `$HOME/Develop/app/dengmengmian/MuxLayer-cleanup-r7`（`git worktree remove --force`，删除前 tracked status clean；其 ignored 内容为构建产物/已复制账本）；`git worktree prune`；`git branch -d feature/cleanup-center-r7`（输出 `Deleted branch feature/cleanup-center-r7 (was b0d07ac8)`）。
- 清理后 `git worktree list`：仅 main 与其它任务 `MuxLayer-agent-gateway-r1 [feature/agent-gateway-r1]`；`git branch`：仅 `feature/agent-gateway-r1`（其它任务，保留）与 `main`。未触碰其它任务工作区/分支。

### 3.2 进程
- 终止本轮测试 Lab 的 `agentgate-serve`（PID 82137 main-post-rel、84482 unified-rel）与本轮 `caffeinate -di`（PID 45383）；确认无 R7 测试 MuxLayer app/helper 进程。
- 保留：全局 `agentgate-serve` 82901、rescue 21795、其它任务 vite 73461/esbuild 73473、`agent-gateway-r1` worktree；宿主周期性 `caffeinate -i -t 300`（非 R7 测试辅助进程，自动过期）；`MuxLayer-agent-gateway-r0` 等其它会话资源未动。

### 3.3 测试产物与临时资源
- `~/Library/{WebKit,Caches}/com.mengmian.agentgate.cleanup-r7-acceptance` 已删除；Preferences/HTTPStorages/SavedApplicationState/AppSupport 同名 test-ID 无残留（逐目录检查）；正式 `com.mengmian.agentgate` 未触碰。
- 精确删除 10 个 R7/unified/main-post 临时 Lab（`muxlayer-cleanup-center-r2-3-r7-final-{dbg5,rel}`、`muxlayer-cleanup-r3-final-{r7final-dbg5,r7final-dbg6,r7final-r7dbg3,r7final-r7rel2,r7final-rel3,unified-dbg,unified-rel}`、`muxlayer-cleanup-r7-lab`、`muxlayer-cleanup-r7-main-post-{dbg,rel}`）与 144 个本轮日志/临时脚本/清单文件（`final_*`、`build_unified_*`、`main_*build*`、`postmerge_*`、`r7_*`、`clean*_r7*log`、`dbg_final_r7*`、`f8-r7*`、`upd_gates.py`、`collect_final.py`、`untracked_evidence` 等，共 154 精确路径）；使用精确名称/归属匹配，无宽泛通配清理，未触碰其它会话 `/private/tmp/muxlayer-t-*`、`muxlayer-cli-arm`、`muxlayer-release-assets`、`muxlayer-runs.tsv`、`muxlayer-build.log`/`vitest.log` 等未确认归属文件。
- 清理后检查：`find /private/tmp -maxdepth 1 -name 'muxlayer-cleanup*'` 为空；test-ID 目录无残留；`/Applications/MuxLayer.app` SHA-256 前缀 `6cddc514da769914` 不变；`git status` 仅剩本轮待提交的 evidence JSON（随后随最终文档提交）。

### 3.4 保留交付资产
- 保留 tracked：`crates/muxlayer-cleanup`、`src-tauri/src/cleanup`、前端 Cleanup、`scripts/cleanup-acceptance/`（含 Swift 源、R2.3/R3–R6/R7 脚本、模板、`verify_final_evidence.py`）、`docs/cleanup-center/r7/` 正式文档与脱敏证据/截图、`final-gates.json`、`final-closure.md`、`final-candidate-summary.json`、`final-evidence-manifest.json`、`final-metrics.json`、`historical-454-mapping.json`、`post-merge-unified-results.json`、`post-integration-main-results.json`、限制清单。
- 保留 gitignored 开发账本副本 `docs/dev/cleanup-center-r7/`（未提交）；main 构建 `src-tauri/target/` 为开发构建输出；`scripts/cleanup-acceptance/r3ui`、`r3win` 为可重建 helper 二进制（与 manifest 记录 SHA 一致，保留供后续脚本复跑）。

最终输出：`WORKTREE_CLEANUP=PASS`、`ARTIFACT_CLEANUP=PASS`。
