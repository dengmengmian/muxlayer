# R8 本地合入与临时资源清理

## 本地合入

- 特性分支：`cleanup-center-r8`，提交 `dbc1de9 feat(cleanup-r8): rebuild cleanup center UX, full-disk scan, and safety fixes`。
- 合入方式：本地 `main` 上 `git merge --no-ff cleanup-center-r8`，merge commit `0cf9e0381d7131c70a62fa299f89aedef4c3f769`。
- 未 push、未创建 PR、未打 tag、未 release、未强推。
- 合入后验证：`git branch --show-current=main`、`tsc --noEmit` PASS、`r8_full_disk_dev_test` 5/5 PASS；合并树与通过 Desktop 验收的代码树一致（差异仅文档）。
- 本地特性分支 `cleanup-center-r8` 保留，未删除。

## 临时资源清理台账

### 已删除（本轮创建且验收后不再需要）

| 资源 | 说明 |
|---|---|
| `/private/tmp/muxlayer-cleanup-r3-final-r8-lab` | 隔离 HOME/夹具/测试 DB/隔离区（含 `locked-dir` 需先 chmod 后清除），验收结束后删除 |
| `/private/tmp/r8-pnpm-bin` | 本地测试用 pnpm 缓存包装脚本 |
| `/tmp/r8-lab-run.log`、`/tmp/r8-home-run.log`、`/tmp/r8-commit.log`、`/tmp/r8-merge.log`、`/tmp/now*.png` | 临时日志/调试图 |
| `~/Library/WebKit/com.mengmian.agentgate.cleanup-r8-acceptance` 等 6 处测试 ID 宿主残留 | `r.clean_test_artifacts` 清理，未触碰生产 ID |
| 本轮验收启动的 debug MuxLayer 进程 | 逐个 `pkill -9` 清理，未触碰其他工作树/生产进程 |
| `src-tauri/target/debug/bundle/dmg`、`.../MuxLayer.app.tar.gz` | 本轮构建误产物，已删除；其余 `target` 属既有构建缓存 |

### 保留（正式产物/证据）

| 资源 | 原因 |
|---|---|
| 代码、测试、脚本、`docs/cleanup-center/r8/` | 本次正式交付，已提交本地 main |
| `/private/tmp/muxlayer-cleanup-r8-evidence/`（44 文件，含截图/result JSON/summary） | 正式验收证据，项目外保留，不提交真实 HOME 原始截图 |
| 本地分支 `cleanup-center-r8` | 任务要求保留任务分支 |
| 现有其他 worktree、生产 MuxLayer 进程、真实用户文件 | 未动 |

### 未清理/限制

- `src-tauri/target/debug/bundle/macos/MuxLayer.app` 为本轮 Debug 验收构建产物，位于 gitignore 构建目录；如需严格清除可后续删除，不影响代码与测试。
- 真实 HOME 只读扫描数据未落盘到仓库；仅保留汇总 JSON。
