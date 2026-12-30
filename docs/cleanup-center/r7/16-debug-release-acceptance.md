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
