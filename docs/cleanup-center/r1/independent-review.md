# 独立审计（只读 Subagent + 主 Agent 复核）

完成主要功能后，启动独立只读 Subagent 审计核心安全/正确性（不告知主 Agent 结论），逐行核查 `plan.rs`/`execute.rs`/`fs_safety.rs`/`protection.rs`/`rustmod.rs`/`scan.rs`/`worktree.rs`、`src-tauri/src/cleanup/*`、`src/store/cleanup.ts` 与 `src/pages/cleanup/*`。结论：删除链路/计划状态机/持锁执行未发现高危缺陷；提出 5 中危 + 7 低危，主 Agent 复核后逐项处理如下。

| # | 级别 | 发现 | 处置 |
|---|---|---|---|
| 1 | 中 | 非锚定多段 pattern（如 `**/target`）只匹配到路径末尾，不保护后代 | **已修**：非锚定多段改为前缀匹配（路径及其后代）；先写 RED 测试 `non_anchored_pattern_with_multiple_segments_protects_descendants` → GREEN；删除无用 `match_segments` |
| 2 | 中 | `protections_add/remove` 不持 state 锁、不拒绝执行中；`begin_execute` policy 在锁外加载；`dev_roots_set` 检查/保存/stale 非原子 | **已修**：`begin_execute` 持有 state 锁时加载 settings/rules 并构造 policy；保护规则 mutation 持锁且执行中返回 `CLEANUP_PLAN_ALREADY_STARTED`；`dev_roots_set` 单锁贯穿校验/保存/标 stale |
| 3 | 中 | 计划/执行仅相信扫描快照中的 Cargo 版本字符串，未现场验证当前工具链 | **已修**：`create_plan` 与 `run_execute` 现场调用 `rustmod::cargo_version()` + `is_verified_cargo_version`；未验证/切换后不满足则拒绝或全部跳过 |
| 4 | 中 | `dev_roots_set` 先检查 FORBIDDEN 后 canonicalize，symlink 可绕过 | **已修**：先 canonicalize，再对原始与 canonical 路径双重 FORBIDDEN 检查；失败直接拒绝 |
| 5 | 中 | store `loadScanResult` 无请求代次/scanId 校验，旧响应可覆盖新快照；后端 `scan_result_json`/`rust_probe_json` 不拒绝 stale | **已修**：store 增加 `scanLoadSeq` + status.scanId 校验，`startScan`/`saveDevRoots` 使旧请求失效；后端两个命令对 `current.stale` 返回 `PLAN_EXPIRED` |
| 6 | 低 | rustmod `read_dir(build_dir)`/`incremental` 失败静默当空，不标 unknown/incomplete | **已修**：读取 build_dir 失败 → Unknown 状态原因；incremental 读取失败 → Unknown row + profile reason（保留）；核心测试通过 |
| 7 | 低 | `catch_unwind` panic 路径 `fail_history` 将所有项写 Failed/0 字节并声称保留 | **部分修**：文案改为明确“可能已部分删除且不会恢复，请重新扫描核对”；历史逐项增量写入为残余限制（见 `known-limitations.md`） |
| 8 | 低 | `lock_matches` 仅在同路径不同身份时返回 false | **已修**：要求首候选与成员 lock 路径与身份相等、target_lock 路径与身份也相等（或均 None） |
| 9 | 低 | Worktree ignored 可再生名称启发式先于保护规则，`target/secret.pem` 漏保护审计 | **已修**：先 `policy.is_protected(worktree.join(trimmed))`，命中则列入 ignoredProtected 并记录原因 |
| 10 | 低 | `allSkipped` 未排除 failed；`historyDisplayStatus` 把含失败项显示为 skipped | **已修**：`PlanDialog allSkipped` 要求 `totals.failed === 0`；`historyDisplayStatus` 加 `itemsFailed` 参数（默认 0），列表/详情传入；先写 RED 测试再 GREEN |
| 11 | 低 | `pollPlanResult` 吞错导致无限轮询；`loadHistoryDetail` 迟到响应覆盖 | **已修**：捕获错误写 `planError` 并停止轮询（PlanDialog 运行态展示）；`loadHistoryDetail` 在 await 后校验 `historyDetailId === id` |
| 12 | 低 | 扫描取消只在阶段/项目间检查，运行中的 cargo metadata/git 最长 5–10s 不可中断 | **未修（记录限制）**：核心扫描取消响应实测 4–6ms（纯文件系统阶段）；外部只读命令阻塞窗口见 `known-limitations.md` |

另：审计确认未发现高危缺陷；TOCTOU 最终 `unlinkat(REMOVEDIR)` 极小窗口与威胁模型一致，已在 `filesystem-safety-validation.md` 记录。所有修复后重新运行 core clippy/fmt/tests（42 tests）、desktop clippy + 2205 lib tests、CLI clippy + 1636 lib tests、frontend format/lint/tsc/967 tests/build。

## 主 Agent 自行发现并修复

- 英文 UI 显示后端中文原因（完成/取消/历史明细）：PlanDialog 结果原因改用 `reasonText`；新增 `PlanDialog.test.tsx` 先 RED 后 GREEN。
- 取消结果 Completed 计数混入部分完成；历史详情 Completed/Skipped 混入 partial/cancelled：新增 `historyItemBreakdown` 测试先 RED 后 GREEN，UI 拆分展示。
- 手动真实取消测试暴露 “清理被取消，已删除的文件不会恢复” 中文直出与卡片计数错误 → 正是上面两项修复的来源。
- 初始 `src-tauri/Cargo.lock` 因 `walkdir = "2.5.1"` 触发 40+ 行无关传递升级 → 放宽为 `"2.5"` + 手工最小 lock 条目，`--locked --offline` 验证通过（`dependency-and-license-audit.md`）。
- 前端 Prettier/ESLint/TS 错误与 i18n 未使用 key 若干轮清理；Sidebar.test 期望更新新增 `/cleanup` 入口。
