# 最终候选、本地 main 与集成状态

## 1. 提交与候选身份（本地，未 push）

| 身份 | Commit | Tree | Debug SHA-256 | Release SHA-256 |
|---|---|---|---|---|
| 清理验收候选（完整 84 场景矩阵） | `20e5afb0966b2dc6c039575b805c175eec7496db` | `f39cefd47fab5e0f591d4a2f6bfe121be618be21` | `082c83ff7e943c3d0c1dc2e214bdcc88b07742a32a11cbac675e498ddf6de252` | `22b4b6a456bebc6b1c1e22c1375faab2ca24bd678840f837d0c6c68e914bfbdf` |
| 统一候选（并入 main R1 458e5353） | `bfc417f068eb127b2bf45629a908b3bd9fc4e956` | `700d1274537e1c1b87219bcb75b1545499d8a34c` | `2489a12bbdcf7156ddb73146db68fed3d7bbfc2126fb698335066d493af6af0b` | `184d7032a2692c9f3f2d87cdd0365ffad455f52e1185923a59c0158ddf716e94` |

- 证据 checkout 说明：Debug 42 场景在 `20e5afb0`；Release 35 场景（含 Release R7 9 场景）在 `0a668a37`；Release R23 7 场景在 `d99685ee`。三者 Cleanup 产品子树一致，Release 二进制 SHA 一致；详见 `12-test-isolation-and-acceptance-integrity.md` 与 manifest。
- 统一候选 6 份复验结果保存在 `evidence/post-merge-unified-results.json`；Cleanup 产品子树与清理候选逐路径一致。
- 完整验收后仅文档/验收脚本/verify 脚本变更，产品源码子树未变；最终 main 合入后再次从 main 干净源码构建。

## 2. 本地 main 集成状态（已完成）

| 项 | 值 |
|---|---|
| 初始 main | `ffe70993f081923cd1ad34f96ee2c57a42a58c75` |
| 集成前 main | `458e5353a5aa2086336ce61bb8487875dfffdd50`（含 R0.1/R1 Agent Gateway 6 commits，已合并入 feature `c587c9e7`） |
| 集成方式 | `git merge --ff-only feature/cleanup-center-r7`（main `458e5353` → `b0d07ac823c6787f36d8b0800ff7bdca257c6d16`，tree `7aa9d236a6647848dfda020cd9dd1253339827ec`） |
| 后续脚本提交 | `17edab9bccbd98384b92ec417049951e1d6bf1a6`（仅 `scripts/cleanup-acceptance/r7prod.py` 跳过当前测试 app 以正确归属外部生产进程；产品子树不变）；最终 main 验证 tree `842c7681c05f1aeb1433ce68f8774d72a0e5acbd` |
| 其他并行任务 | 未触碰 `feature/agent-gateway-r1` / worktree / 全局进程；未 push/tag/release |
| 合入后复验 | PASS：main clean；工程检查 cargo fmt/check/clippy/test（1444 passed/0 failed/37 ignored）、tsc+eslint src+prettier、vitest 1102/UI CSS 62；main 干净源码重建 Debug `6a6cf393…` / Release `f7cf048a…`（隔离 bundle id）；R7-SCOPE 33/33 + R7-REFRESH 16/16 + R7-CROSSMOD 12/12 在两个 main 构建 dirty=false PASS（`evidence/post-integration-main-results.json`）；Cleanup 产品子树与 20e5afb0/bfc417f0 逐路径一致 |
| 清理 | PASS：合并 worktree/分支删除、10 Lab + 144 临时文件（154 精确路径）清理、test-ID 产物清理、无 R7 测试进程；见 `24-cleanup-ledger.md` |
