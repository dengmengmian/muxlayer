# 最终统一候选

| 项 | 值 |
|---|---|
| 开发基线 main | `81978df22569c26c558e25f77bd133900c4442f2` / tree `6db6116f899cd7c8a29d381b257712e1987cfa8b` |
| 产品实现提交（分支 `cleanup-center-r1`） | `c3bf179fc43cf07a66bf88e860c6d52051fe2c15`（tree `94a943797ac48d4f368ee09b250aee3d486d17a5`）— 增加开发项目空间分析与 Rust 编译缓存清理 |
| 文档提交 / 验收候选提交 | `73018843313012d4c8e1dac5c955e64aa2a7a234`（tree `792814520b07d4c8e73e4a2c6673c9e0345d335a`）— 保存清理中心设计与 R1 验收摘要文档 |
| 源码状态（构建时） | 开发 Worktree `git status --porcelain` 为空（clean）；前端 `dist` 删除后由 `pnpm build` 从提交源码重建 |
| Rust 工具链 | rustc 1.95.0 / cargo 1.95.0 |
| Node / pnpm | Node v25.2.1 / pnpm 11.27.1 |
| 版本 | MuxLayer 2.0.22 |
| DB 迁移 | 未 bump `CURRENT_SCHEMA_VERSION=12`；仅 `ensure_additive_tables()` 追加 `cleanup_settings/cleanup_protections/cleanup_history/cleanup_history_items` |
| 资源版本 | 前端 dist 由最终提交构建；specta bindings 由测试生成并提交，无 drift |
| Debug .app 路径 | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer/src-tauri/target/debug/bundle/macos/MuxLayer.app`（构建时源码来自同 tree 的 clean worktree；共享 Cargo target 缓存） |
| 实际运行二进制（验收副本） | `/tmp/muxlayer-cleanup-center-r1-lab/app/MuxLayer.app/Contents/MacOS/MuxLayer`（已归档 SHA 到 `evidence/logs/app-binary.sha256`；lab 副本在临时清理时删除） |
| 二进制 SHA-256 | `7fb5842722d5dd7bc1b3c860577007ff3440bd204b6fcab70cdeb4075655363b`（大小 158,141,912 bytes） |
| 构建命令 | `pnpm build` → `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r1-lab CARGO_TARGET_DIR=<main>/src-tauri/target pnpm exec tauri build --debug --bundles app` |
| 构建结果 | `.app` 与 `.app.tar.gz` 生成；命令在 updater 签名步骤因缺少 `TAURI_SIGNING_PRIVATE_KEY` 返回 1（既有仓库要求，非编译失败）；未验证签名/公证/发布分发 |
| 构建环境 | macOS 27.3.1 (26C91) arm64 / APFS / `/usr/bin/git` 2.54.0 |

最终候选运行时相关树 `792814520b07d4c8e73e4a2c6673c9e0345d335a` 在合入 main 后保持未变（后续仅允许 docs-only 记录提交，不改 `src/`、`crates/`、`src-tauri/`、Cargo 配置）。

## 基于候选的最终真实冒烟（20:07–20:12）

- 启动最终 `.app`（隔离数据目录），进入清理中心：中文界面正常，扫描 13 个 lab 项目（含 slow）；选择 slow → 生成计划（现场 cargo 1.95 验证通过）→ 确认 → `全部完成`：1 对象、实际释放 109 MB、卷变化参考 +121 MB、0 跳过/0 失败（`final-03-result.png`）；`slow` 项目随后 `cargo build` 重新编译新增源码并通过（真实增量重建生成新 session）。
- 多根目录真实 UI 验证：设置页通过“输入路径”添加第二根目录 `/tmp/.../perf/root/perf10k` → 列表显示 2 个开发根目录并自动扫描发现 perf10k → 点击移除该根目录后恢复 1 个根目录，原目录仍存在（未删除目录）；截图 `final-04-multiroot.png`、`final-05-multiroot-projects.png`。
- 带审计修复的最终代码测试证据：core 42 项（6 unit + 36 integration）、desktop lib 2205、CLI lib 1636、frontend 967、clippy/fmt/eslint/tsc/prettier/build 全绿。
