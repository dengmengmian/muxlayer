# 测试隔离与验收完整性（Final）

## 1. 隔离边界
- 所有验收 Desktop 构建使用隔离 Bundle ID `com.mengmian.agentgate.cleanup-r7-acceptance`（构建通过 `MUXLAYER_DATA_DIR_ID` + `--config` 覆盖 identifier 并核验 plist）。
- 数据目录：`~/Library/{WebKit,Caches,Application Support,Preferences,HTTPStorages,SavedApplicationState}/com.mengmian.agentgate.cleanup-r7-acceptance` 以及各 Lab 内 `HOME`（`R3_LAB/R7_LAB/HOME`）。
- 破坏性测试（清理计划/隔离/恢复/卸载/重复文件删除/DB 故障注入）全部在 `/private/tmp` 隔离 Lab 的合成 fixture 中执行；真实 HOME 只做只读全盘扫描；sentinel 前后核对。
- `/Applications/MuxLayer.app`、正式 `com.mengmian.agentgate` DB/WebKit、真实项目/工具链均未改动；未调用 `sfltool`。

## 2. 证据信封与完整性校验
- 每个场景 result 记录 `mode/scenario/commit/tree/dirty/binary_sha256/expected_binary_sha256/script_sha256/helper_sha256/checks`；`dirty` 必须为 false，binary 与预期一致，`executed_checks == len(checks)`，每条 check 必须显式 `pass=true`。
- 最终 84 场景清单：`docs/cleanup-center/r7/evidence/final-evidence-manifest.json`（Debug 42 + Release 42，共 1546 条检查）；指标摘要：`evidence/final-metrics.json`；候选摘要：`evidence/final-candidate-summary.json`。
- `scripts/cleanup-acceptance/verify_final_evidence.py` 只读复核：场景数/唯一 (mode,scenario)/检查数/E2E-01..36 全 ID/脚本与 helper SHA/二进制 SHA/候选 commit-tree/137 门禁身份与状态/无个人路径。合入前 `--premerge`、关闭后默认严格模式均须输出 `VERIFY_OK`。
- 证据执行 checkout 说明：Debug 全矩阵与 Release R7 主体运行于 `20e5afb0`；Release R3–R6/CROSS/UI/R7 运行于 `0a668a37`；Release R23 运行于 `d99685ee`。三者的 Cleanup 产品子树逐路径一致（verify 脚本校验），Release 二进制 SHA 字节一致（`22b4b6a4…`），差异仅为非 Cleanup Agent 页面格式化与后续验收脚本；manifest 保留真实执行 commit/tree，不伪造统一 checkout。

## 3. 外部并行任务与生产 sentinel
- 验收期间其他并行会话存在外部生产 MuxLayer 进程（如 main worktree / DesktopR1.app）。`r7lib.py::diff_sentinel` 与 `r7prod.py` 仅记录 active 外部进程 PID，并仅在存在外部生产进程时排除其运行期 WebKit/Caches 运行时标记路径（`__external_prod_pids__` 前后并集）；生产 AppSupport/DB 与所有测试 ID 路径始终严格比对，任何测试 ID 写入/DB 变化仍 FAIL。
- 该归属规则不适用于 Cleanup 自身进程，不豁免任何测试数据路径。

## 4. 负向控制与恒真检查治理
- 移除历史恒真 `sc.check(..., True)`；每个关键安全断言至少对应一个负例（重复执行冲突、同大小不同内容、计划后文件变化、权限变化、云占位/最后副本/非 UTF-8、DB ENOSPC/只读/触发器失败/锁/损坏、恢复冲突/崩溃、取消后保留上一快照、刷新期间改范围被拒等）。
- 故障注入 10/10：core/Tauri `cleanup_fault_injection_test`、`fileplans::closure_fault_tests` 8/8、`cleanup_r7_test` 8/8；负控在隔离 Lab 运行，不消耗真实磁盘（ENOSPC 通过受限测试文件系统/配额注入实现，不写满系统盘）。
- 验收脚本修复记录见缺陷账本 R7-SCRIPT-01 / AUDIT-E；去除空过、扩大 fixture、精确 AX 按下校验、分页批次与字段精确值比对。

## 5. 未在最终证据中伪造/拼接
- 未把旧二进制结果当作最终候选；所有 manifest 场景 binary SHA 与记录候选一致。
- 合入 main 后统一候选重新构建并在 Debug/Release 上重跑受影响 R7-SCOPE/REFRESH/CROSSMOD，与完整清理验收证据分开记录。
