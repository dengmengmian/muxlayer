# R2.3 F5 — 本地 main 集成与合入后复验

## 身份记录

| 字段 | 实际值 |
|---|---|
| PRE_INTEGRATION_MAIN_SHA | `8d41582bac6d275da46bde7254f11305b3f70c81` |
| PRE_INTEGRATION_MAIN_TREE | `7c6f8867d31d09e8554842d5cbd4ff50c7b01182` |
| VALIDATED_CANDIDATE_SHA | `c3f85d8041d117239d104efe7627901195656be4` |
| VALIDATED_CANDIDATE_TREE | `c7b557ce637343025d0b458d2cf35c23571fd533` |
| VALIDATED_BINARY_SHA256（debug 功能验收） | `d75788551b8da4898111838d0bbbf17acfa83453ce507853deee340ae5a959a8` |
| VALIDATED_BINARY_SHA256（Release 性能） | `a8aa90589070e93b44bc12e2e7582a53f64adbe2d3e1de63319a03f0ed2d2409` |
| INTEGRATION_METHOD | `git switch main && git merge --ff-only cleanup-center-r2-3`（fast-forward，无合并冲突） |
| POST_INTEGRATION_MAIN_SHA | `467d363ecd8a5879f63dbd196919f69e2b00927b` |
| POST_INTEGRATION_MAIN_TREE | `c23c8cc65aa955b698139ad6292b02f019376c80` |
| PRODUCT_SOURCE_IDENTITY_MATCH | YES：`git diff c3f85d8..467d363 -- ':!docs'` 为空；`467d363` 相对候选仅 docs 变更 |
| VALIDATED_CANDIDATE_IS_ANCESTOR | YES：`git merge-base --is-ancestor c3f85d8 main` 成功 |
| OTHER_CHANGES_PRESERVED | YES：`8d41582` 保留为 main 祖先，含远端截图 OCR/翻译与透明代理扩展提交；本轮仅新增 R2.3 提交 |

集成本身将 main 从 `8d41582` 直接快进到分支 tip `467d363`；该 tip 包含候选 `c3f85d8` 与其后的 docs-only 提交。合入后在 main 上完成 F6 文档收尾并提交（docs-only，可能使最终 main HEAD/tree 前进；产品源码与构建输入不变）。

## 合入后复验（main `467d363` 工作区）

证据目录：`docs/dev/cleanup-center-r2-3/evidence/final/integration/`（本地忽略）。

| 项 | 结果 | 证据 |
|---|---|---|
| Cleanup Core 测试 | `cargo test -p muxlayer-cleanup --locked`：128 tests 全通过（20 个测试目标，0 failed） | `post-main-tests.log` |
| Tauri Cleanup Store 测试 | `cargo test --manifest-path src-tauri/Cargo.toml --locked cleanup::`：7 passed / 0 failed / 2213 filtered out | `post-main-tests.log` 尾段 |
| 前端 Cleanup 测试 | 6 files / 44 tests passed（types/format/store/PlanDialog/CleanupFixes/WorktreesBlockers） | `post-main-frontend-tests.log` |
| 应用身份 | 复用 final debug `.app`（SHA `d7578855…`），产品源码与构建输入与 `c3f85d8` 一致 | `build/identity.txt` |
| Desktop 主线冒烟 | 真实隔离 `.app` 启动→Cleanup Center→只读快照→Rescan（UI 14.8s）→选择 node-web→清理 1 项：`全部完成`，已清理文件计入空间 4.00 KB，观察卷变化参考 −12.0 KB，跳过 0/失败 0；history 行数 19→20；Worktree 页加载显示过期/正在扫描状态；TERM 退出后 `alive=no` | `desktop/screenshots/FINAL-MAIN-SMOKE-*.png`、`desktop/scenarios/FINAL-MAIN-SMOKE/`、`desktop/screenshots/manifest.jsonl` |

说明：清理产物/历史写入隔离 App Data 与 `/tmp` 隔离 lab，未触碰真实 `~/Develop/app/`、正式数据库或 `/Applications/MuxLayer.app`。

## 结论

`R2_3_LOCAL_MAIN_INTEGRATION = PASS`，`R2_3_POST_INTEGRATION_VALIDATION = PASS`。最终 36 场景验收对应 `c3f85d8` / debug 二进制 `d7578855…`；合入后复验对应 main `467d363` 但复用同一二进制（产品 diff 为空），未重新构建相同应用。