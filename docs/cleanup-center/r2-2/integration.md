# R2.2 最终候选、本地 main 集成与临时清理
- 分支 `cleanup-center-r2-2`；提交 02642fd（构建单元清理）/43cdc71（worktree+刷新统计）/4c3bc37（审计修复）/文档提交；合入方式 `git merge --ff-only`（无其他并行提交）。
- 最终候选代码提交：4c3bc37（tree 见 git rev-parse 4c3bc37^{tree}），与 main 最终代码树一致（仅追加 docs）；未 push/PR/Tag/Release。
- 构建身份：Desktop build1 由 02642fd+43cdc71 于 08:15 构建（MuxLayer.app 168.5MiB，binary SHA-256 843aca202089af8623f7b74d91d86cb7218533a8ee606967972a1a51f82dfec3；updater 私钥缺失导致 tauri 命令退出 1，.app 本体成功）；4c3bc37 仅核心/前端变化，未重新打包最终 `.app`（FINAL_CANDIDATE/POST_INTEGRATION PARTIAL，如实披露）。
- 集成后复验（main）：`cargo test -p muxlayer-cleanup` 18 二进制全绿；`cargo test --manifest-path src-tauri/Cargo.toml cleanup::` 7 项；`cargo check --manifest-path src-tauri/Cargo.toml`；`npx tsc --noEmit`、`npx eslint src --max-warnings=0`、`vitest` 全绿；`git diff --check` 干净；真实目录只读 probe（4c3bc37 工作树）结果备份在 evidence。
- 临时清理：停止并删除 `/tmp/muxlayer-cleanup-center-r2-2-lab`（含隔离 HOME/DB/测试工程/Worktrees/截图临时）、删除 `/tmp/r22-*` 临时输入输出、删除临时 Swift 自动化工具二进制与 probe 示例（未入库）、删除本地分支 `cleanup-center-r2-2`；未触碰 `/Applications/MuxLayer.app`、用户真实 target/Worktree/分支/工具链、其他任务 /tmp 资源。保留本地忽略证据 `docs/dev/cleanup-center-r2-2/{progress.md,evidence/**}`（audit JSON、截图13张、真实 probe 摘录）。

## 追记（完成后实际结果）
- 本地 main 在 R2.2 开发期间被其他任务推进（`9e15026` Windows 兼容重构 + release v2.0.23 + `c025587` 合并 origin/main）；已以 `--no-ff` 合并本分支，解决 `tree.rs`（平台 dispatch/tree_unix 拆分）与 `worktree.rs`（raw_id 改用 platform::os_bytes）冲突，保留双向能力。合并提交 `70d31a1`；随后修复 i18n 未使用键（`8769a3a`，移除 `cleanup.snapshot.refreshed`/`cleanup.wt.metrics.protected`）。
- 最终 main HEAD `8769a3adb7bf6a37ef9c5faa0d516fb5087ee4d9`，tree `e2cde838bbeec3ade191dc747bf29ab04b0cdd4b`；合并后复验：core 18 测试二进制全绿、src-tauri cleanup:: 7、cargo check、tsc、eslint src、vitest 72 文件 1058 项、git diff --check。
- 临时清理已执行：lab 目录（HOME/DB/测试工程/Worktrees）、/tmp/r22-*、tools 二进制与脚本、probe 示例、已合并分支 `cleanup-center-r2-2`；保留本地忽略证据（audit JSON、real probe 摘录、13 张截图、progress.md）；未触碰真实用户目录/工具链/正式安装/其他任务资源。
