# 最终候选、本地 main 与集成状态

## 1. 提交与候选身份（本地，未 push）

| 身份 | Commit | Tree | Debug SHA-256 | Release SHA-256 |
|---|---|---|---|---|
| 清理验收候选（完整 84 场景矩阵） | `20e5afb0966b2dc6c039575b805c175eec7496db` | `f39cefd47fab5e0f591d4a2f6bfe121be618be21` | `082c83ff7e943c3d0c1dc2e214bdcc88b07742a32a11cbac675e498ddf6de252` | `22b4b6a456bebc6b1c1e22c1375faab2ca24bd678840f837d0c6c68e914bfbdf` |
| 统一候选（并入 main R1 458e5353） | `bfc417f068eb127b2bf45629a908b3bd9fc4e956` | `700d1274537e1c1b87219bcb75b1545499d8a34c` | `2489a12bbdcf7156ddb73146db68fed3d7bbfc2126fb698335066d493af6af0b` | `184d7032a2692c9f3f2d87cdd0365ffad455f52e1185923a59c0158ddf716e94` |

- 证据 checkout 说明：Debug 42 场景在 `20e5afb0`；Release 35 场景（含 Release R7 9 场景）在 `0a668a37`；Release R23 7 场景在 `d99685ee`。三者 Cleanup 产品子树一致，Release 二进制 SHA 一致；详见 `12-test-isolation-and-acceptance-integrity.md` 与 manifest。
- 统一候选 6 份复验结果保存在 `evidence/post-merge-unified-results.json`；Cleanup 产品子树与清理候选逐路径一致。
- 完整验收后仅文档/验收脚本/verify 脚本变更，产品源码子树未变；最终 main 合入后再次从 main 干净源码构建。

## 2. 本地 main 集成状态（预合入）

| 项 | 值 |
|---|---|
| 初始 main | `ffe70993f081923cd1ad34f96ee2c57a42a58c75` |
| 集成前 main | `458e5353a5aa2086336ce61bb8487875dfffdd50`（含 R0.1/R1 Agent Gateway 6 commits，已合并入 feature `c587c9e7`） |
| 当前 main | 仍为 `458e5353`，工作区 clean；尚未 fast-forward |
| 合入方式（计划/实际后补） | 待全部预合入门禁+最终复核通过后 `git merge --ff-only feature/cleanup-center-r7`；记录写入最终执行报告与 `final-gates.json` |
| 其他并行任务 | 未触碰 `feature/agent-gateway-r1` / worktree / 全局进程；未 push/tag/release |
| 合入后复验 | PENDING（Phase 15：主源码身份、工程检查、Debug/Release 重建、R7 scope/refresh/cross-module 与安全核心冒烟、产品 Tree 差异） |
| 清理 | PENDING（Phase 16，见 `24-cleanup-ledger.md`） |
