# 最终门禁

状态仅使用 PASS / PARTIAL / FAIL / BLOCKED / NOT_APPLICABLE。本地工程闭环与正式发布资格分开。

## A. 基线/架构

| 门禁 | 状态 | 依据 |
|---|---|---|
| BASELINE_VERIFIED | PASS | baseline.md；main 4e67115 clean |
| R1_IMPLEMENTATION_VERIFIED | PASS | R1 代码/文档在主仓库且 main HEAD 包含 c9b5b21 之后修复 |
| R1_REMEDIATION | PARTIAL | r1-remediation.md：签名 BLOCKED、键盘逐项人工走查受限 |
| EXISTING_ARCHITECTURE_REUSE | PASS | 统一核心模型/SQLite/Tauri/React |
| INDEPENDENT_IMPLEMENTATION | PASS | independent-implementation.md |
| THIRD_PARTY_CLEANER_FREE | PASS | 未引入第三方清理代码/CLI/规则 |
| PRIVATE_LICENSE_BOUNDARY | PASS | UNLICENSED/publish=false 保持 |
| DEPENDENCY_AUDIT | PASS | dependency-and-license-audit.md |

## B. Rust

| 门禁 | 状态 | 依据 |
|---|---|---|
| CARGO_CAPABILITY_MATRIX | PASS | rust.md 矩阵（已知版本只读/能力组合开放） |
| CARGO_VERSION_COMPATIBILITY | PARTIAL | 1.94/1.98 仅规则/fixture；本机真实仅 1.95；1.90/未知只读 |
| CARGO_LOCK_PROTOCOL | PASS | 构建锁探测/快照/复核/构建中阻止；测试 |
| RUST_ARTIFACT_CLASSIFICATION | PASS | Profile bundle 结构校验/未知保留/候选保护；测试 |
| RUST_LIGHT_CLEANUP | PASS | R1 incremental + R2 实测 |
| RUST_STANDARD_CLEANUP | PARTIAL | 实现+默认选择规则/测试；未单独完成完整真实 E2E 样本 |
| RUST_FULL_BUILD_CLEANUP | PASS | 隔离 lab 完整模式 9 项真实清理+重建/测试/运行 |
| RUST_CUSTOM_CLEANUP | PARTIAL | 实现+选择/零选择/一致性测试；独立完整 E2E 样本未单独留证 |
| RUST_SHARED_TARGET_PROTECTION | PASS | 共享目录只读保护+测试 |
| RUST_CANDIDATE_BINARY_PROTECTION | PASS | 根目录/候选/自定义输出保护+真实 lab 验证+测试 |
| RUST_CONCURRENT_BUILD_PROTECTION | PASS | 构建锁占用/缺失/未知阻止+计划后变化测试 |
| RUST_REAL_REBUILD | PASS | 真实构建/测试/运行成功 |
| RUST_GLOBAL_CACHE_BOUNDARY | PASS | Cargo 全局只读；隔离/真实边界 |

## C. Git Worktree

| 门禁 | 状态 | 依据 |
|---|---|---|
| WORKTREE_DISCOVERY | PASS | 多仓库/状态/身份/只读发现；测试与真实扫描 |
| WORKTREE_REPOSITORY_GROUPING | PASS | UI 按仓库分组/汇总；截图与扫描 |
| WORKTREE_INTEGRATION_EVIDENCE | PASS | ancestry 明确/内容证据仅疑似/unknown 阻止；测试 |
| WORKTREE_DIRTY_PROTECTION | PASS | dirty/staged/untracked/冲突阻止；测试+UI 实测 |
| WORKTREE_IGNORED_PROTECTION | PASS | 任何 ignored 默认阻止；测试+真实 .env/未知 ignored |
| WORKTREE_SECRET_PROTECTION | PASS | .env/密钥/受保护本地文件阻止+测试/app |
| WORKTREE_ACTIVE_TASK_PROTECTION | PASS | 已知 active 阻止、unknown 不推荐；测试；外部活动未知边界披露 |
| WORKTREE_REAL_REMOVAL | PASS | 正式 Desktop 真实移除已合并 worktree；目录/注册/其他工作树核验 |
| WORKTREE_BRANCH_PRESERVATION | PASS | 移除后分支存在且 HEAD 一致；不执行分支删除 |
| WORKTREE_BATCH_REMOVAL | PASS | 批量移除+计划后新增文件跳过+部分结果历史 |
| WORKTREE_REGISTRATION_SAFETY | PASS | 仓库级 prune 全选/预览/执行后其他注册与分支核验；policy/roots 审计修复 |
| WORKTREE_POST_REMOVAL_VALIDATION | PASS | 目录缺失/注册/其他注册/分支复核；异常记部分完成 |

## D. 多语言

| 门禁 | 状态 | 依据 |
|---|---|---|
| NODEJS_PROJECT_CLEANUP | PASS | 隔离真实清理+离线恢复+运行；保护源码/锁/外链 |
| NPM_CACHE | PASS（只读边界） | 统计只读，不自动清理；安全边界实现 |
| PNPM_STORE_SAFETY | PASS | 隔离官方 prune 测试；真实 sibling 只读；不删 Store 根 |
| YARN_CACHE | PARTIAL | 只读识别/保护；环境未安装 Yarn，未实际清理 |
| GO_BUILD_CACHE | PASS | 隔离真实 go clean -cache 67MB→8KB+重建测试运行 |
| GO_MODULE_CACHE_BOUNDARY | PASS | 只读、不执行 modcache 清理；测试/真实扫描 |
| PYTHON_GENERATED_CACHE | PASS | pycache 源文件校验+清理测试；唯一字节码阻止 |
| PYTHON_VENV_SAFETY | PASS | 隔离真实 venv 清理+重建运行；系统/Conda/无依据阻止 |
| PIP_UV_CACHE | PARTIAL | pip 官方 purge 受控实现/测试；uv 未安装仅只读 |
| ELECTRON_CACHE | PARTIAL | allowlist tree 清理+测试+symlink 负控；无真实 Electron 构建实验 |
| SWIFT_PACKAGE | PARTIAL | 静态识别/只读保护；不开放实际清理 |
| XCODE_DERIVED_DATA | PARTIAL | 只读统计；实际清理不开放 |
| MULTI_ECOSYSTEM_BATCH | PARTIAL | 统一计划/混合风险保护/跨项目选择实现与测试；未完整真实一次性跨语言全组合 E2E |
| REAL_DEPENDENCY_RESTORE | PASS | Node 离线、Python 重建、Rust 重建、Go 重建恢复通过 |

## E. 统一安全

全部 PASS：SOURCE_CODE_PROTECTION、USER_DATA_PROTECTION、SECRET_PROTECTION、UNKNOWN_FILE_PROTECTION、FILESYSTEM_IDENTITY、TOCTOU_PROTECTION（残余边界披露）、UNTRUSTED_PROJECT_SAFETY、EXTERNAL_COMMAND_BOUNDARY、EXTERNAL_COMMAND_CANCELLATION、PLAN_INTEGRITY、SELECTION_CONSISTENCY、DUPLICATE_TARGET_DEDUPLICATION、EXECUTION_SCOPE、CONCURRENT_EXECUTION_PROTECTION、CANCEL_AND_PARTIAL_FAILURE、HISTORY_AND_CRASH_RECOVERY、NEGATIVE_CONTROLS、ZERO_UNAUTHORIZED_MUTATION。依据 security.md、测试、独立审计修复与真实隔离 lab。

## F. 产品

| 门禁 | 状态 |
|---|---|
| DESKTOP_INTEGRATION | PASS |
| REAL_TAURI_E2E | PASS（核心链路；E2E-15/部分组合 PARTIAL 见 validation） |
| MACOS_WKWEBVIEW | PASS |
| NATIVE_DIRECTORY_PICKER | PASS |
| VISUAL_QUALITY | PASS（最终项目/Worktree/全局缓存截图已查看；历史/深色/窄屏在前序候选验证） |
| KEYBOARD_ACCESSIBILITY | PARTIAL（AX/Space/标签/焦点逻辑通过；逐键全链路人工走查未全） |
| I18N | PASS（中英文、R2 原因/错误码/结构化文案；新后端业务状态主要用 code；个别长尾中文说明可能未翻译） |
| DARK_AND_LIGHT_THEME | PASS |
| RESPONSIVE_LAYOUT | PASS（窄窗口修复后复验） |
| PERFORMANCE | PARTIAL（10k/100k/真实 118 万对象完成；100 万单目录压力/R1 历史二进制对比未做） |
| RESOURCE_RELEASE | PASS（子进程组回收、取消、无僵尸；最终 app/lab 进程清理见 integration） |

## G. 真实价值

全部 PASS（带边界）：REAL_USER_READONLY_SCAN、REAL_USER_DATA_UNCHANGED（首次 rustup 事件已恢复；除该已恢复系统工具链事件外真实项目文件未改）、REAL_PROJECT_DISCOVERY、REAL_SPACE_ACCOUNTING、REAL_WORKTREE_ANALYSIS、R1_R2_VALUE_COMPARISON（规则回放估算）、REAL_CLEANUP_VALUE_ASSESSMENT。

## H. 工程集成

| 门禁 | 状态 |
|---|---|
| ENGINEERING_CHECKS | PASS（fmt/clippy/tsc/eslint/prettier/core tests/store tests/frontend 968 tests/build/git diff --check） |
| CROSS_FEATURE_REGRESSION | PARTIAL（Desktop 启动/导航清理中心/扫描/Worktree/全局缓存/历史等冒烟；未覆盖全部既有业务深度） |
| INDEPENDENT_REVIEW | PASS（前后端审计均完成、高中中风险修复并回归，低风险残余披露） |
| FINAL_CANDIDATE | PASS（见 integration.md） |
| CLEAN_SOURCE_BUILD | PASS（隔离候选从工作树构建；main 集成后同树） |
| LOCAL_MAIN_INTEGRATION | PASS（见 integration.md） |
| POST_INTEGRATION_VALIDATION | PASS（见 integration.md） |
| TEMPORARY_CLEANUP | PASS（见 integration.md） |
| WORKSPACE_INTEGRITY | PASS（用户文件未覆盖；主工作区 clean；见 integration.md） |
