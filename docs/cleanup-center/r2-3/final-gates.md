# R2.3 最终门禁

| 门禁 | 状态 | 说明 |
|---|---|---|
| R2_3_BASELINE_VERIFICATION | PASS | main/branch/commit/tree/源码/历史材料基线核实 |
| R2_3_HISTORICAL_ISSUE_REVIEW | PASS | R1–R2.2 问题台账复核并文档化 |
| R2_3_HISTORICAL_REMEDIATION | PASS | 历史核心问题均已修/回归或记录低风险边界 |
| R2_3_SCAN_SIDE_EFFECT_SAFETY | PASS | 隔离负控+toolchain/settings 哈希；W-4/W-6 保守边界 |
| R2_3_TOOLCHAIN_PROTECTION | PASS | 1.90/1.94/1.95/1.98/stable 不变；pin 只读/冲突阻止 |
| R2_3_EXTERNAL_PROBE_SAFETY | PASS | Git filter/fsmonitor/env/cwd/proc group 负控 |
| R2_3_FILESYSTEM_SAFETY | PASS | fd 相对/身份复核/取消预复核/无 unsafe |
| R2_3_USER_DATA_PROTECTION | PASS | 真实目录零清理；负控 unknown/protected 哈希不变 |
| R2_3_PLAN_INTEGRITY | PASS | TTL/重验/只缩/规则变化失效/E2E 目标变化跳过 |
| R2_3_BUILD_CONCURRENCY_SAFETY | PASS | flock 锁检测/E2E-28 BUILD_IN_PROGRESS 跳过 |
| R2_3_NEGATIVE_CONTROLS | PASS | 伪造产物/links/env/hidden/filter 全保留 |
| R2_3_RUST_BUILD_UNIT_OWNERSHIP | PASS | 内容格式+fingerprint 交叉校验；16/1736/868 units |
| R2_3_RUST_MIXED_DIRECTORY | PASS | rust-units-mixed 实测 218 删除/0 修改/残差保留 |
| R2_3_RUST_MULTI_VERSION | PASS | 1.90/1.94/1.95/1.98 + 祖先/共存/pin 测试 |
| R2_3_RUST_NATIVE_OUTPUT_PROTECTION | PASS | cdylib/staticlib/native dSYM/最终二进制保留测试 |
| R2_3_RUST_REAL_CLEANUP | PASS | C5 六轮 + Desktop 大规模真实清理 |
| R2_3_RUST_REAL_REBUILD | PASS | 各轮重建/测试/运行 exit0；mega 720 suite ok |
| R2_3_WORKTREE_CLASSIFICATION | PASS | 主/merged/dirty/untracked/unmerged/detached/locked/env/regen/submodule 分类 |
| R2_3_WORKTREE_REAL_REMOVAL | PASS | demo-regen-root 移除+分支保留 |
| R2_3_WORKTREE_BATCH_REMOVAL | PASS | 5项/2项批处理，部分失败如实 |
| R2_3_WORKTREE_BRANCH_PRESERVATION | PASS | 所有成功/失败项分支 commit 保留 |
| R2_3_WORKTREE_FAILURE_RECOVERY | PASS | Failed GIT_REMOVE_FAILED 明确、无自动重试 |
| R2_3_NODEJS_REGRESSION | PASS | 清理+offline install+test；源码锁不变 |
| R2_3_PYTHON_REGRESSION | PASS | venv/__pycache__ 清理，ghost 保留，重建运行 |
| R2_3_GO_REGRESSION | PASS | GOCACHE 清理/重建/run/test |
| R2_3_GLOBAL_CACHE_REGRESSION | PASS | 白名单/只读/官方 Go+pip/隔离 |
| R2_3_SCAN_PERFORMANCE | PARTIAL | release core 26.8s mean 达 <60s；最终 debug Desktop 真实+lab 61.5s 超目标 |
| R2_3_PERFORMANCE_AB_COMPARISON | PASS | 5 对有效 A/B 全原始数据保留 |
| R2_3_MEMORY_OPTIMIZATION | PASS | CGU 全量读→流式；RSS 451.6→265.1MiB |
| R2_3_RESOURCE_MEASUREMENT | PARTIAL | core process RSS/CPU 有；WKWebView/WebKit 子进程分项与 30min 驻留未测 |
| R2_3_MILLION_FILE_STRESS | PASS | 1,000,003 files 11.27s / 250.2MiB |
| R2_3_REPEATED_SCAN | PASS | 10 次 7.79s，RSS/totals 稳定 |
| R2_3_SCAN_CANCEL | PASS | UI 取消→只读过期；核心 cancel tests |
| R2_3_SNAPSHOT_RESTORE | PASS | 最终二进制 1.00s 恢复到清理页；只读横幅 |
| R2_3_LOCAL_REFRESH | PASS | root2 13ms snapshot、1.32s UI、标注不代表完整扫描 |
| R2_3_RUNTIME_RESOURCE_STABILITY | PARTIAL | 多次扫描/取消/崩溃无失控进程；缺长时驻留采样 |
| R2_3_SPACE_ACCOUNTING | PASS | 统一口径、估算/计入/卷delta 区分 |
| R2_3_ACCOUNTING_RECONCILIATION | PASS | 351.05 GiB 字节级对账，历史报告错误已记录 |
| R2_3_HARDLINK_ACCOUNTING | PASS | live nlink 语义 + 联合清理实测 + final 文案修正 |
| R2_3_OVERLAP_DEDUPLICATION | PASS | unit/profile 互斥、父/子根去重、共享块/全局隔离测试 |
| R2_3_ACTUAL_RELEASE_MEASUREMENT | PASS | freed/planned/shared + observed delta 参考；不宣称精确物理释放 |
| R2_3_LARGE_SCALE_CLEANUP | PASS* | 1709项/58564文件/2.71GB on e9b；最终 binary 只复验较小规模与核心同码（*严格F3见候选门禁） |
| R2_3_LARGE_SCALE_CANCEL | PASS* | 855项 446后取消 445+1partial+409cancelled（e9b） |
| R2_3_CRASH_RECOVERY | PASS | final SIGKILL→RecoveryRequired/Interrupted/不续跑 |
| R2_3_HISTORY_ACCURACY | PASS | 各轮 DB/UI/磁盘一致；失败/跳过/部分/中断正确 |
| R2_3_REAL_USER_READONLY_ANALYSIS | PASS | final Desktop 真实只读扫描；核心 release 重扫 |
| R2_3_REAL_USER_DATA_UNCHANGED | PASS | 无真实清理；toolchain/settings 未变；只移配置 |
| R2_3_REAL_STORAGE_VALUE | PASS | 356.26 GiB conservative + 分类/重点/对比 |
| R2_3_DESKTOP_BUILD | PASS | final exit0 `.app` + SHA |
| R2_3_DESKTOP_HISTORICAL_E2E | PARTIAL | 18/18 已执行（e9b）；final 未全部重放（F3） |
| R2_3_DESKTOP_NEW_E2E | PARTIAL | 18/18 已执行（e9b + final 修复重验）；final 未全部重放（F3） |
| R2_3_MACOS_WKWEBVIEW | PASS | 真实 Tauri WKWebView + AX/CGEvent/截图 |
| R2_3_VISUAL_QUALITY | PASS | 中英/深浅/1024×700/1280×800/1440×900 截图与越界审计 |
| R2_3_KEYBOARD_ACCESSIBILITY | PASS | Tab/Shift+Tab/Escape/默认安全焦点/危险需显式勾选；焦点恢复不可观测低风险 |
| R2_3_I18N | PASS | 英文全流程+新增文案中英回归测试 |
| R2_3_PRODUCT_USABILITY | PASS | 选择汇总/原因/估算说明/卷参考/历史可核查；见 known 限 |
| R2_3_RUST_ENGINEERING_CHECKS | PASS | fmt/check/clippy/tests 128 |
| R2_3_FRONTEND_ENGINEERING_CHECKS | PASS | tsc/eslint/prettier/vitest1092/build |
| R2_3_DESKTOP_ENGINEERING_CHECKS | PARTIAL | Tauri cleanup 7 ok；全量 2213 未跑；既有 clippy 非本轮文件 |
| R2_3_DATABASE_REGRESSION | PASS | 隔离 SQLite 迁移/快照/历史/重启恢复/真实表读写 |
| R2_3_NETWORK_CENTER_REGRESSION | PASS | 隔离实例页面真实加载 |
| R2_3_MODEL_GATEWAY_REGRESSION | PASS | 隔离实例页面/配置读取、未启动真实代理 |
| R2_3_AGENT_GATEWAY_REGRESSION | PASS | 页面加载；CLI 未安装提示，无真实调用 |
| R2_3_CROSS_FEATURE_REGRESSION | PASS* | 9 个侧栏模块真实打开冒烟；Tauri 全量单测未跑记 PARTIAL（见上） |
| R2_3_INDEPENDENT_IMPLEMENTATION | PASS | 未复制第三方；无新增依赖/unsafe |
| R2_3_DEPENDENCY_LICENSE_REVIEW | PASS | Cargo/npm lock 无新增；未运行 cargo-deny（无工具/无变更） |
| R2_3_INDEPENDENT_REVIEW | PARTIAL | 分离阶段二次审查完成，无外部独立 Agent；W-4/W-6 保留边界 |
| R2_3_REMEDIATION_REGRESSION | PASS | D-1/D-2 RED→GREEN + final 复验；历史 findings 回归 |
| R2_3_FINAL_CANDIDATE | PARTIAL | 候选 646889a 干净、构建一致；未全量重放 36 Desktop 场景（F3） |
| R2_3_FINAL_BINARY_IDENTITY | PASS | b127b39a… 来自最终候选 commit/tree；未验收后改产品码 |
| R2_3_LOCAL_MAIN_INTEGRATION | BLOCKED | 严格 F3 最终候选 36 场景重放未完成，按门禁不合并 main；候选分支保留待评审 |
| R2_3_POST_INTEGRATION_VALIDATION | NOT_APPLICABLE | 尚未合入 main；候选二进制已做最终候选验证 |
| R2_3_TEMPORARY_CLEANUP | PASS | 本轮 lab/probe/临时日志/隔离 app 已清理，回收 6,387.8MiB；未合并开发分支按规则保留；未动用户资源 |
| R2_3_DAILY_USE_READINESS | PASS | 核心安全/性能/日常流程可用；局部流程证据缺口不影响日常使用判断 |
| R2_3_OVERALL_CLOSURE | PARTIAL | F3 重放缺口 + Desktop debug 性能/资源部分 |
| DEVELOPER_CLEANUP_MODULE_CLOSURE | PARTIAL | 见上；未发现未关闭的 Critical/High/阻塞 Medium 安全缺陷 |
| R3_IMPLEMENTATION_READINESS | READY | 开发者清理底座/证据足以进入 R3，不沿用未关闭风险 |
| OVERALL_RELEASE_READINESS | NOT_READY | 缺正式签名/公证/Updater；另有 PARTIAL 流程与性能缺口 |

> *标注 PASS* 的项目：功能结果真实通过；因最终 commit 仅影响 Worktree 失败分类与硬链接文案，大清理等未受影响路径未在 final 重放，严格 F3 统一记入最终的 DESKTOP/FINAL_CANDIDATE PARTIAL。
