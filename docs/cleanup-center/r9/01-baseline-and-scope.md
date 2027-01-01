# 基线与范围

## 基线记录（开始执行前）

- `git status --short --branch`：`## main...origin/main`（工作区干净；审计资产已在 `4fba70c` 提交）
- `git rev-parse HEAD`：`4fba70c29c27c1b476a95e11fd196b1e4e165f02`
- `git rev-parse HEAD^{tree}`：`41934e33a4e4cd4749dee4f2806d1573e44b56a0`
- 当前分支：`main`；开发分支：`cleanup-engine-r9`
- `git worktree list`：仅主工作目录
- `git remote -v`：`origin https://github.com/dengmengmian/muxlayer.git`
- 最近提交：`4fba70c docs(cleanup-r9): add master audit docs and engine audit scripts`、`f5f870c docs(cleanup-r8)...`

## 范围

权威输入：`docs/cleanup-center/r9-master-audit/` 与 `scripts/cleanup-engine-audit/`。
本轮实际修改范围：`crates/muxlayer-cleanup/src`（Cargo 锁、重复文件硬链接、Git tracked node_modules、构建/空间统计、Windows 编译兼容）、相关测试、`src/pages/cleanup/DuplicatesPage.tsx`、`src/types/cleanupR3.ts`、i18n messages。

未修改：Tauri commands、真实扫描协调器、数据库/索引、应用卸载、Desktop 扫描编排。
