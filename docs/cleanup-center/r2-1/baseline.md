# R2.1 基线

| 项 | 值 |
|---|---|
| 主仓库 | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer` |
| 初始 main HEAD / tree | `05b822a00bac061447af1c997329fc991a0689f3` / `5dfd14c006415349f898c0f483433ed8999e60c8` |
| 初始工作区 | clean；无其他任务未提交修改 |
| R2 代码候选 | `b8121588ee7b13a68fb96ff680328f7ef26d02c1`（已成为 main 祖先） |
| 开发分支 | `cleanup-center-r2-1`（本地，未 push） |
| macOS / 架构 | macOS 27.3.1（Build 26C91），arm64 |
| 工具链 | rustc/cargo 1.95.0（stable → 1.95.0）；已装 1.90.0 / 1.94.0 / 1.95.0 / 1.98.0；Node v25.2.1 / pnpm 11.27.1；Go 1.26.0；Python 3.9.6 |
| 构建/发布 | Tauri debug bundle；updater 私钥缺失（仅缺签名，`.app` 本体成功生成）；未替换 `/Applications/MuxLayer.app`；未 push/PR/Tag/Release |

说明：
- 开发直接在本地分支上进行，未创建独立开发 Worktree（避免双份 Tauri target 构建），主工作区始终仅含本轮改动。
- 基线测试：`cargo test -p muxlayer-cleanup` 70 项全绿；`src-tauri` cleanup store 6 项、前端 71 文件 968 项基线绿（后续新增后：核心 104 项、store 7 项、前端 1056 项）。
- 本机既有 `npx eslint .` 因忽略目录中历史脚本 `docs/dev/cleanup-center-r0-1/tests/gen-docs.mjs` 解析错误失败（基线环境问题，非本轮引入）；本轮以 `npx eslint src --max-warnings=0` 覆盖全部前端源码并通过。

## 历史结论复核（摘要）

| 历史结论 | 当前代码/证据复核 | 是否充分 | 本轮处理 |
|---|---|---|---|
| 首次真实扫描触发 rustup 自动安装并破坏 stable 链接 | R2 issue-ledger/executive-summary 有叙述；未保留逐命令时间线与原始前后快照 | 否（历史证据有限） | 独立复核 + 新发现 rustup proxy 会写 `settings.toml`；改为直接执行工具链 `bin/cargo` 并负控测试 |
| Cargo 1.90 仅只读 / 1.94/1.98 规则验证 | 本轮真实隔离构建 1.90/1.94/1.95/1.98；发现 1.90 metadata 无 build_directory、1.98 新增两锁文件 | 已补强 | 真实构建→清理→重建验证 |
| Profile 归属 deps 名称白名单不足 | 本轮改为 `.fingerprint` 哈希交叉校验 + 增量硬链接 inode 证据（新格式）+ 旧版 CGU 结构/哈希/内部 crate 名一致性 | 已补强 | 真实目录发现旧版命名与未哈希输出；旧版已安全支持，未哈希输出保守阻止 |
| Worktree 398 条记录仅 ~1 可移除 | 实测 398→400 记录中 381 为主工作树，19 额外 Linked Worktree（6 已集成，13 无法确认，1 推荐移除） | 已修正口径 | 主工作树独立分类 NotApplicable；ignored 三分类 |
| ignored 一律阻止 | 改为 protected / unknown / regenerable 三分类；可再生需完整验证证据 | 已补强 | 真实 worktree 测试与 UI |
| 真实目录 54.13 GiB 可清理 | 本轮只读重扫实测（见 validation.md）；R2 值未考虑旧版 CGU 命名/ownership 证据与 1.90 固定工具链 | 需修正 | 重算并区分数据变化与算法变化 |
| 性能 100.06 s / 149.4 MiB | 本轮同目录只读扫描 61.057 s（真实目录，见 performance.md）；合成 1M 单项目持平 | 已复测 | 并行化与快照复用 |
| E2E/键盘/视觉 PARTIAL | 本轮真实 Desktop 复验并记录（见 validation.md） | 部分边界保留 | 如实披露 |
