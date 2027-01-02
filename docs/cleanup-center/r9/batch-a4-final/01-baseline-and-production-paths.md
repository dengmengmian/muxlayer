# 基线与仓库实际状态

## Git 实际状态（开始前）
- 提示词假设：分支 `cleanup-r9-a4`，HEAD `0d4bc71`，`main` 未合入。
- 实际：worktree clean，当前分支 `main`，HEAD `7440a69 merge(cleanup-r9): integrate Batch A production closure (A4)`；`7440a69^{tree}` 与 `0d4bc71^{tree}` 均为 `450837ccfdd2c24857f7718ae34d31d7a7357e8e`（A4 代码已合入 main）。
- 因要求“不修改 main、在专项分支本地提交”，从 `7440a69` 创建本地分支 `cleanup-r9-a4`。`main` 保持 `7440a69`。

## 环境
- Darwin 25.6.0 / macOS 26.6.2；Apple M3；8 逻辑核；16GiB；APFS；`/private/tmp` 可用约 84GiB。
- rustc/cargo 1.98.0；sqlite 3.51.0；node v24.13.0；pnpm 11.27.1；python 3.14.7。
- 用户 `~/.cargo/config.toml`：`build.rustc-wrapper = "sccache"`，`incremental = true`（F1-04 根因）。
- 桌面会话：`CGSSessionScreenIsLocked=Yes`（无法执行真实 Desktop 交互验收，不绕过锁屏）。
- 真实扫描范围：`/Users/mengmian/Develop/app`、真实 HOME、整个内部磁盘；全部只读。

## 本轮代码提交
| Commit | 内容 |
|---|---|
| `613b5c4` | Cargo 夹具隔离；轻量应用发现不再 codesign/mdls + 证据状态 + 按需富化；结构化外部进程 trace；Smart/App 证据差分测试 |
| `3583e39` | Large 对象级增量（索引按路径查询 + fallback 条件）；Cargo metadata/git ls-files/version 缓存；模块计划路由统一到 globalPlanCreate；全局页/导航调整；bindings 更新 |
| 文档提交（本轮末尾） | 报告与脱敏证据；不改生产/测试行为 |
