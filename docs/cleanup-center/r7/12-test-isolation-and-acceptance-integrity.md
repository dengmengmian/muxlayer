# 测试隔离与验收完整性（Final）

## 1. 隔离边界
- 所有验收 Desktop 构建使用隔离 Bundle ID `com.mengmian.agentgate.cleanup-r7-acceptance`（构建通过 `MUXLAYER_DATA_DIR_ID` + `--config` 覆盖 identifier 并核验 plist）。
- 数据目录：`~/Library/{WebKit,Caches,Application Support,Preferences,HTTPStorages,SavedApplicationState}/com.mengmian.agentgate.cleanup-r7-acceptance` 以及各 Lab 内 `HOME`（`R3_LAB/R7_LAB/HOME`）。
- 破坏性测试（清理计划/隔离/恢复/卸载/重复文件删除/DB 故障注入）全部在 `/private/tmp` 隔离 Lab 的合成 fixture 中执行；真实 HOME 只做只读全盘扫描；sentinel 前后核对。
- `/Applications/MuxLayer.app`、正式 `com.mengmian.agentgate` DB/WebKit、真实项目/工具链均未改动；未调用 `sfltool`。

## 2. 证据信封与完整性校验
- 每个场景 result 记录 `mode/scenario/commit/tree/dirty/binary_sha256/expected_binary_sha256/script_sha256/helper_sha256/checks`；`dirty` 必须为 false，binary 与预期一致，`executed_checks == len(checks)`，每条 check 必须显式 `pass=true`。
- 最终 84 场景清单：`docs/cleanup-center/r7/evidence/final-evidence-manifest.json`（Debug 42 + Release 42，共 1546 条检查）；指标摘要：`evidence/final-metrics.json`；候选摘要：`evidence/final-candidate-summary.json`。
- `scripts/cleanup-acceptance/verify_final_evidence.py` 只读复核：场景数/唯一 (mode,scenario)/检查数/E2E-01..36 按 Debug/Release 各自全 ID/脚本与 recorded helper SHA 对照 evidence commit blob/本地传递依赖完整性/二进制 SHA/候选 commit-tree/统一候选 6 份结果/历史 454 映射/137 门禁身份与状态/无个人路径。合入前 `--premerge` 强制合入/复验/清理/closure 仍为 pending，关闭后默认严格模式要求全 137 PASS+CLOSED；两者均须输出 `VERIFY_OK`。`r3ui`/`r3win` 为 `.gitignore` 二进制，需 `build_tools.sh` 生成后校验当前工具 SHA。
- 证据执行 checkout 说明：Debug 全部 42 场景运行于 `20e5afb0`；Release 35 个场景（含 Release R7 全部 9 场景）运行于 `0a668a37`，Release R23 7 场景运行于 `d99685ee`；20e5afb0 上 Release 场景为 0。三者的 Cleanup 产品子树逐路径一致（verify 脚本校验），Release 二进制 SHA 字节一致（`22b4b6a4…`），差异仅为非 Cleanup Agent 页面格式化与后续验收脚本；manifest 保留真实执行 commit/tree，不伪造统一 checkout。

## 3. 外部并行任务与生产 sentinel
- 验收期间其他并行会话存在外部生产 MuxLayer 进程（如 main worktree / DesktopR1.app）。`r7lib.py::diff_sentinel` 与 `r7prod.py` 记录 active 外部进程 PID；当存在外部生产进程时，`r7prod.py` **按路径类别聚合排除**生产运行时标记路径（`~/Library/{WebKit,Caches,Preferences,HTTPStorages,Saved Application State}/com.mengmian.agentgate*`）的变化，而不是按具体写入 PID 追踪；生产 AppSupport/DB 与所有测试 ID 路径始终严格比对，任何 test-ID 写入或 AppSupport/DB 变化仍 FAIL。该机制仅用于避免外部并行任务运行期缓存误报，存在“外部进程活跃时会放过生产运行时路径误写”的已知残余风险（见 `25-known-limitations.md` L11）。
- 该归属规则不适用于 Cleanup 自身进程，不豁免任何测试数据路径。

## 4. 负向控制与恒真检查治理
- 移除历史恒真 `sc.check(..., True)`；每个关键安全断言至少对应一个负例（重复执行冲突、同大小不同内容、计划后文件变化、权限变化、云占位/最后副本/非 UTF-8、DB ENOSPC/只读/触发器失败/锁/损坏、恢复冲突/崩溃、取消后保留上一快照、刷新期间改范围被拒等）。
- 故障注入 10/10：core/Tauri `cleanup_fault_injection_test`、`fileplans::closure_fault_tests` 8/8、`cleanup_r7_test` 8/8；负控在隔离 Lab 运行，不消耗真实磁盘（ENOSPC 通过受限测试文件系统/配额注入实现，不写满系统盘）。
- 验收脚本修复记录见缺陷账本 R7-SCRIPT-01 / AUDIT-E；去除空过、扩大 fixture、精确 AX 按下校验、分页批次与字段精确值比对。最终独立审计仍指出若干弱断言（如 s_r7_scope 的“or”部分结果判断与 `排除` 文本、s_r7_real 仅断言覆盖报告、s_r23_rust 文件数/构建锁 `or`、s_cross_module 的 `or "Scan"`、s_visual_full E2 截图未入库）；已补留 E2/关键视觉截图，其余弱断言按限制账本 `25-known-limitations.md` L12 披露。

## 5. 未在最终证据中伪造/拼接
- 未把旧二进制结果当作最终候选；所有 manifest 场景 binary SHA 与记录候选一致。
- 合入 main 后统一候选重新构建并在 Debug/Release 上重跑受影响 R7-SCOPE/REFRESH/CROSSMOD，与完整清理验收证据分开记录。
