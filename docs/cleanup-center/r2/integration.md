
# 最终候选、主线集成、集成后验收与临时资源清理

## 最终候选

| 项 | 值 |
|---|---|
| 开发分支 | `cleanup-center-r2`（本地，未 push） |
| 候选提交 | `b8121588ee7b13a68fb96ff680328f7ef26d02c1` |
| 候选 Git tree | `ae5b95d8f2831a3bdaedcf861dfb00056c047999` |
| 工作区 | clean |
| Rust 工具链 | rustc/cargo 1.95.0 `stable-aarch64-apple-darwin -> 1.95.0-aarch64-apple-darwin` |
| 构建命令 | `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r2-lab pnpm tauri build --debug --bundles app` |
| 构建退出码 | 1（应用本体与 `.app`/`.tar.gz` 已生成；仅 updater 签名因缺 `TAURI_SIGNING_PRIVATE_KEY` 失败） |
| 候选二进制 | `<dev-worktree>/src-tauri/target/debug/bundle/macos/MuxLayer.app/Contents/MacOS/MuxLayer` |
| 候选二进制 SHA-256 | `b0bf253553f92636fd3cb83f6d2618c434c2878e403d3874abcda46c0cd9911c`（与最终 main 构建相同） |
| 依赖锁文件 | `Cargo.lock` 无版本变化（仅 rustix feature 开启）；前端锁文件未变 |

## 本地 main 集成

- 集成前 main HEAD：`4e6711512f0dec03ad004406033b7dc7d4d70e48`，工作区 clean，无并行未提交修改。
- `git merge --ff-only cleanup-center-r2` 成功（fast-forward，无冲突）。
- 集成后 main HEAD（代码合并提交）：`b8121588ee7b13a68fb96ff680328f7ef26d02c1`，tree `ae5b95d8f2831a3bdaedcf861dfb00056c047999`（与候选完全一致）。
- 主工作区在合并前无未提交改动；合并没有覆盖或回退任何用户/其他任务修改。
- R2 文档提交（仅 `docs/cleanup-center/r2/integration.md` 及此前文档已包含于候选）不改变应用源码；最终 main HEAD 见交付报告或 `git rev-parse HEAD`。
- 未 commit 用户已有修改（无）、未 push、未建 PR/Tag/Release、未替换 `/Applications/MuxLayer.app`（本机已装正式版进程未触碰）。

## 集成后验收

- 从最终 main 构建：`src-tauri/target/debug/bundle/macos/MuxLayer.app`，binary SHA-256 `b0bf253553f92636fd3cb83f6d2618c434c2878e403d3874abcda46c0cd9911c`（应用本体 164.43 MiB；updater 签名仍 exit 1，未伪造）。
- 用隔离数据目录 ID `com.mengmian.agentgate.cleanup-r2-lab` + 隔离 lab HOME 启动最终 main `.app`（独立进程，未触碰用户已装 MuxLayer pid）。
- WKWebView 真实启动、导航清理中心、重新扫描隔离 lab：发现 22 项目、总占用 65.9 MB、可清理估算 58.6 MB；切换 Worktree 模式显示 10 个 Worktree/1004 KB/0 B 可清理构建产物，并展示主工作树/locked/untracked/.env/detached/unmerged 等阻止原因；全局缓存页展示 Cargo/npm 只读、pnpm/go/pip/Electron 状态与隔离缓存统计。
- 最终 main tree 与已完整验收候选 tree 完全一致，复用候选的 70 个核心测试（10+3+7+11+6+10+5+6+5+6+1 分布）、Tauri store 6 测试、前端 71 文件 968 测试、fmt/clippy/tsc/eslint/prettier/production build 证据；最终 main 额外完成构建、启动、扫描、Worktree 危险模式切换与三页冒烟。
- 最终 lab 进程已停止（仅本轮 pid）；用户 `/Applications/MuxLayer.app` 进程未触碰。

## 临时资源清理（仅本轮创建）

| 对象 | 处理 |
|---|---|
| `/tmp/muxlayer-cleanup-center-r2-lab`（375 MB：隔离 lab 项目、缓存、HOME、SQLite/日志） | 已删除 |
| `/tmp/r2-scan-harness`、`/tmp/r2-audit-target`（~198 MB） | 已删除 |
| `/tmp/r2-perf-10000`（39 MB）、`/tmp/r2-perf-100000`（391 MB） | 已删除 |
| `/tmp/axdo` 生成二进制、`/tmp/r2-*.log/*.txt/*.png/*.json/*.pid/*.marker` | 已删除 |
| `~/Library/Application Support/com.mengmian.agentgate.cleanup-r2-lab` | 已删除 |
| R2 开发 Worktree `/Users/mengmian/Develop/app/dengmengmian/MuxLayer-cleanup-center-r2` | 已安全移除（已合入 main，工作区 clean） |
| 本地分支 `cleanup-center-r2` | 已 `git branch -d`（已合并） |
| 本轮创建的应用进程（候选/最终 main lab app） | 已停止，无残留；未触碰用户正式版/其他 Agent 进程 |
| `/tmp/r2_spec.md`（任务输入文件，非本轮测试产物） | 保留（非本轮创建） |

- 本轮无用户数据被清理；保留本机忽略目录 `docs/dev/cleanup-center-r2/` 中的脱敏前本地分析/证据（不纳入 Git），以及主仓库最终构建 `.app` 作为候选证据。
- 真实用户开发目录未做任何清理；本轮创建临时环境实际释放约 1.1 GB（含开发 Worktree 构建产物目标目录清理）。
- 最终 Worktree 列表仅主仓库；最终分支列表仅 main（本轮分支已删）。
- 未 push/PR/Tag/Release；未替换已安装正式版；停止在 R2，未进入 R3。
