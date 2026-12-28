# 基线

| 项 | 值 |
|---|---|
| 主仓库 | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer` |
| R2 开发 Worktree | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer-cleanup-center-r2`（分支 `cleanup-center-r2`） |
| R2 开始时 main HEAD | `4e6711512f0dec03ad004406033b7dc7d4d70e48` |
| R2 开始时工作区 | clean（0 个未提交修改） |
| R1 最终报告 main | `c9b5b2115df4af6e2784ed4d31acbe87dd680165`（是当前 main 的祖先） |
| R1 运行时等价候选 | `73018843313012d4c8e1dac5c955e64aa2a7a234` |
| 工具链 | rustc/cargo 1.95.0（`stable-aarch64-apple-darwin -> 1.95.0-aarch64-apple-darwin`）、Node/pnpm 本机环境、Go、Python3 |

- 实际包含 Cleanup Center R1 源码的是上述主仓库（以 `crates/muxlayer-cleanup` 与 `src-tauri/src/cleanup` 存在及 R1 文档为准）。
- 开始时 main 比 R1 报告多出 3 个提交（清理中心 Linux 编译修复、Rust 依赖安全更新、编译警告/历史合并修复），均已包含在 R2 基线中。
- 开始时无其他未提交修改；开发期间观察到其他任务在相邻工作目录运行 `cargo test`（真实目录只读扫描的并发背景，未触碰其文件/进程）。
- 基线检查全部在独立 Worktree 执行，未修改主工作区已有内容。
