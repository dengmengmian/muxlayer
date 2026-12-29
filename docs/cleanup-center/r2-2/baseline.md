# R2.2 基线
- 仓库 `/Users/mengmian/Develop/app/dengmengmian/MuxLayer`；初始 main `5a95190` / tree `77a3e18…`；开发分支 `cleanup-center-r2-2` 直接在主工作区开发（无额外 worktree）。
- macOS 27.3.1 arm64；rustc/cargo 1.95.0(59807616e)；工具链 1.90/1.94/1.95/1.98；Node 25.2.1/pnpm 11.27.1/Go 1.26.0/Python 3.9.6；磁盘剩余约 169 GiB。
- 基线：`cargo test -p muxlayer-cleanup` 全绿；R2.1 main 状态与文档一致（历史复核见各子文档与 issue-ledger）。R2.1 关键"未开放"项（CodeLeveler deps 233.78 GiB、src-tauri stale CGU）在本轮被重新归因并以单元级清理安全开放/保留。
