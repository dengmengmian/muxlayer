# Debug / Release 验收矩阵与最终构建身份

## 1. 构建身份

| 构建 | 候选 Commit | Tree | 二进制 SHA-256 | 结果 |
|---|---|---|---|---|
| 清理验收候选 Debug | `20e5afb0` | `f39cefd4` | `082c83ff7e943c3d0c1dc2e214bdcc88b07742a32a11cbac675e498ddf6de252` | 42/42 场景 PASS、dirty=false |
| 清理验收候选 Release | `20e5afb0`（证据运行 checkout 0a668a37/d99685ee，Cleanup 子树与 binary 一致） | 见 manifest | `22b4b6a456bebc6b1c1e22c1375faab2ca24bd678840f837d0c6c68e914bfbdf` | 42/42 场景 PASS、dirty=false |
| 统一候选 Debug（并入 main R1） | `bfc417f0` | `700d1274` | `2489a12bbdcf7156ddb73146db68fed3d7bbfc2126fb698335066d493af6af0b` | 合入后复验：SCOPE 33/33、REFRESH 16/16、CROSSMOD 12/12 |
| 统一候选 Release | `bfc417f0` | `700d1274` | `184d7032a2692c9f3f2d87cdd0365ffad455f52e1185923a59c0158ddf716e94` | 合入后复验：同上 |

构建命令（隔离 ID、非签名本地构建）：`MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r7-acceptance pnpm tauri build [--debug] --bundles app --no-sign --config '{"identifier":"com.mengmian.agentgate.cleanup-r7-acceptance","bundle":{"createUpdaterArtifacts":false}}'`；Debug 约 190.5 MiB、Release 约 56.1 MiB；未替换 `/Applications/MuxLayer.app`。

## 2. 验收矩阵（清理验收候选，Debug = Release 结果）

| 类别 | Debug | Release |
|---|---|---|
| R2.3 36 Desktop 场景 | STATE 39 / ECO 23 / RUST 27 / WT 15 / CANCEL 23 / SCALE 22 / REAL 12 全 PASS | 同左全 PASS |
| R3 / R4 | 87/87 / 75/75 | 同左 |
| R5 DISK / LARGE / DUPES | 43/43 / 37/37 / 66/66 | 同左 |
| R6 / Q | 31/31 / 21/21 | 31/31 / 25/25 |
| CROSS / UI / SFTOOL / STAB / REAL-01 | 25 / 17 / 14 / 28 / 21 | 同左 |
| R7-SCOPE / MEMORY / REFRESH | 33/33 / 15/15 / 16/16 | 同左 |
| R7-PERF 30k / 150k / 500k | 12/12 / 11/11 / 11/11 | 同左 |
| R7-VISUAL / CROSSMOD / REAL FULLDISK | 13/13 / 12/12 / 22/22 | 同左 |
| 工程检查 | cargo fmt/check/clippy/test（1444 pass）、tsc/eslint/prettier、vitest 1102、bindings 无 diff | 同源码统一检查 |

## 3. 合入后统一候选复验
- main R1（Agent Gateway）合并入 feature 后重新构建 Debug/Release；Cleanup 源码子树逐路径与清理候选一致（verify 脚本校验）。
- `R7-SCOPE-01` 33/33、`R7-REFRESH` 16/16、`R7-CROSSMOD` 12/12 在统一候选 Debug 与 Release 上均 PASS，证据 dirty=false、binary SHA 对应 `2489a12b…` / `184d7032…`；6 份结果（checks/details/helper/script SHA）保存在 `evidence/post-merge-unified-results.json`，并由 `verify_final_evidence.py` 校验。
- 全量 Rust workspace（含 R1 测试）、clippy、fmt、tsc/eslint/prettier/vitest 均通过；见 `final-candidate-summary.json`。

## 4. Phase 15 — 合入 main 后最终构建与复验
- `git merge --ff-only feature/cleanup-center-r7`：main `458e5353` → `b0d07ac8`（tree `7aa9d236…`）；随后仅验收脚本 `r7prod.py` 一行修复 `17edab9b`（产品子树未变）。验证提交 `17edab9b` tree `842c7681…`。
- main 干净源码重建（隔离 bundle id `com.mengmian.agentgate.cleanup-r7-acceptance`，`--no-sign`）：
  - Debug `6a6cf393d7e8663a4e86b8b0c0e12cf3c6267ccc7a8bce7edb7883b6abb7c53b`，bundle 237.92 MiB；
  - Release `f7cf048a2251c33cc00e7d710f18a8b3d6a94e882a71427f5e018e181ef552bc`，bundle 103.64 MiB。
- 工程检查：cargo fmt --check / cargo check / clippy / test --workspace --locked PASS（1444 passed, 0 failed, 37 ignored）；tsc、`eslint src --max-warnings=0`、prettier、vitest 80 files/1102 tests、UI CSS 62 pairs PASS。说明：main 工作区存在其它任务未跟踪并 gitignored 的 `docs/dev/cleanup-center-r0-1/tests/gen-docs.mjs`，使 `eslint .` 全库扫描在该非跟踪文件上报解析错误；对 tracked 前端源码 `src` 的等价 ESLint 严格检查通过，且该文件不在任何提交中。
- main 构建真实 Desktop 冒烟（`evidence/post-integration-main-results.json`，全部 dirty=false、binary 对应上述 main SHA）：
  - Debug+Release 各 `R7-SCOPE-01` 33/33（默认 Entire Mac、范围切换/持久化、共享快照复用、重复文件隔离+恢复、排除项、sentinel）、`R7-REFRESH` 16/16（增量刷新/取消/240k 目录 RSS delta 0.3 MiB/磁盘节点刷新取消、重试）、`R7-CROSSMOD` 12/12（非 Cleanup 模块/Network/Settings/主题语言/Cleanup IPC/DB quick_check/窗口/无特权子进程/干净退出/sentinel）。
- 产品 Tree 差异：`git diff 20e5afb0..17edab9b -- <Cleanup 产品子树>` 为空（仅 docs/scripts/verify 与 R1 Agent Gateway 文件变化）；完整 84 场景证据继续有效，main 冒烟覆盖受影响的 R7/跨模块路径。
