# Cleanup Center R7 执行总结

## 结论先行

| 问题 | 结论 |
|---|---|
| 13GB 应用页内存异常根因 | **已确认并修复**：旧 `iconForFile` 每次解码 1024×1024 全尺寸 TIFF/PNG（每图标 ~70–158MB）且无 autoreleasepool、78 并发 IPC；Debug 复测主进程峰值 **210.2 MiB**、稳态 **183.5 MiB**，新 WebKit 峰值 391 MiB（13.8GB → 0.21GB，约 65× 下降） |
| 默认整个 Mac 扫描 | **已实现**：统一 ScanScope（EntireMac 默认 / Home / Volumes / 20 目录 / 100 排除，后端权威校验），三模块共用 |
| 真实全盘只读扫描 | **功能在 pre-final Debug 实测通过（20/21）**：4,297,061 文件 / 851,533 目录 / 654GB 已统计占用 / 53,372 云占位 / 930 无权限目录；大文件复用快照 1.17s，重复文件复用快照 367.5s（2,905 候选、111 组、53 硬链接组）；唯一失败项是验收脚本阶段检测条件错误，已修复，但最终候选因 **macOS 锁屏（需要密码）** 无法再次执行 GUI 验收 |
| 重复文件逐字节确认 | **已实现**：大小分组 → 首/中/尾指纹 → 完整 SHA-256 → 1 MiB 缓冲逐字节对比 + 身份复核；执行前保留副本复核 |
| 全盘扫描与删除权限分离 | **保持/加强**：扫描只读；计划创建/执行均走可失败 `try_policy_now()`；非 UTF-8 路径拒绝；完整副本保护；云占位不读取 |
| 数据一致性 | **已修复**：关键 DB 写错误传播、两阶段 restore、reconcile 状态矩阵、purge/recovery_required、DB 连接池失败记录；`cleanup_r7_test` 4/4 |
| Release Desktop 完整验收 | **BLOCKED（未完成）**：最终候选 Debug/Release 构建成功并完成工程检查，但桌面进入 macOS 锁屏，前台为 loginwindow，AX 窗内容不可用；未绕过登录认证，未虚假标记 Release 验收通过 |
| 历史 R2.3 36 场景 / R3–R6 全矩阵 / 454 检查 | **PARTIAL（未完成）**：修复了已知 3 处恒真断言、焦点恢复和工具可追踪化，但未在最终候选完整重放全部历史 Deskop 场景 |
| 本地 main 合入 | **未合入**：按任务规范，必要门禁未真实通过不得合入；保留已验证候选分支与 worktree |
| 本轮清理 | 仅清理明确归属本轮且不再需要的临时资源；因未合入，保留 `feature/cleanup-center-r7` 分支与 worktree（见 24-cleanup-ledger） |

## 最终源码身份

| 项目 | 结果 |
|---|---|
| 初始 main | `ffe70993f081923cd1ad34f96ee2c57a42a58c75` (tree `ace8b2dcfa8ebd0f082f806a5234937c6cc2e0cf`) |
| 历史 R2.3 基线 | `c3f85d8041d117239d104efe7627901195656be4`（main 祖先） |
| 最终产品候选 | `266481118de78dc717427ce52f953f978cfb9712` (tree `3fc3c427213f7a3a954d18609679df6471044ffd`) |
| 最终 main HEAD | 未推进（保持 `ffe70993…`） |
| Debug Desktop SHA-256 | `35decd0479741871fccd21c7957a47cf77ff3cad61b90cf2b720052fd64536ef` |
| Release Desktop SHA-256 | `44f3fbe03243a83da01a351c457c8f7823f1d8ada571334d71343576d170b080` |
| 构建 | `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r7-acceptance npx tauri build --bundles app --config '{"identifier":"com.mengmian.agentgate.cleanup-r7-acceptance","bundle":{"createUpdaterArtifacts":false}}'`（Debug 加 `--debug`）；exit 0 |
| 前端/绑定 | production build 随 tauri build 完成；`src/lib/bindings.ts` 由 Tauri lib tests 重新生成，无未提交差异 |

## 工程检查（最终候选 2664811）

| 检查 | 结果 |
|---|---|
| `cargo fmt --all --check` | PASS |
| `cargo check --workspace --all-targets --locked` | PASS |
| Root workspace tests | **1437 passed / 0 failed / 37 ignored** |
| `cargo test -p muxlayer-cleanup --locked` | PASS（lib 50 + r7_scope_snapshot 8 + r5_disk/large/dupes 等） |
| Tauri lib tests | **2215 passed / 0 failed / 5 ignored** |
| `cleanup_r7_test` | **4/4 passed** |
| Tauri clippy（cleanup / lib+bins+tests -D warnings） | PASS |
| Core clippy（-D warnings） | PASS |
| Frontend `tsc --noEmit` / `eslint --max-warnings=0` / `prettier --check` | PASS |
| Frontend `vitest run` | **80 files / 1104 tests passed** |
| 最终候选 Debug/Release 构建 | 均 exit 0 |

## 最终机器可读结论（摘要，完整见 final-gates.json）

```
R7_BASELINE_AUDIT = PASS
R7_MEMORY_ROOT_CAUSE = PASS
R7_MEMORY_REMEDIATION = PARTIAL   # pre-final Debug 通过；最终候选 GUI 复测被锁屏阻塞
R7_FULL_DISK_SCAN = PARTIAL        # pre-final Debug 实测；最终候选 GUI 复测被锁屏阻塞
R7_SCAN_SCOPE_UX = PARTIAL         # pre-final Debug 33/33；最终候选 GUI 复测被锁屏阻塞
R7_SHARED_SCAN_ENGINE = PASS       # 代码+核心单测+pre-final 复用实测；诚实披露快照下限
R7_INCREMENTAL_REFRESH = PASS      # 核心测试最终通过（Desktop 未在最终候选验证）
R7_LARGE_SCALE_PERFORMANCE = PARTIAL
R7_REAL_MAC_FULL_DISK = PARTIAL
R7_DATABASE_CONSISTENCY = PASS     # 自动化状态机/DB错误传播测试最终通过；隔离破坏性矩阵未全量重放
R7_TEST_ISOLATION = PASS           # 独立 bundle id + sentinel pre-final 实测；最终代码隔离逻辑未改
R7_ACCEPTANCE_INTEGRITY = PARTIAL
R7_INTERNATIONALIZATION = PARTIAL

R2_3_COMPLETE_DESKTOP_REGRESSION = PARTIAL
R3_APPLICATION_UNINSTALL = NOT_RUN_FINAL
R4_SMART_CLEANUP = NOT_RUN_FINAL
R5_DISK_ANALYSIS = PARTIAL
R5_LARGE_FILES = PARTIAL
R5_DUPLICATE_FILES = PARTIAL
R7_PERFORMANCE = PARTIAL
R6_READONLY_STARTUP_DIAGNOSTICS = NOT_RUN_FINAL

DEBUG_DESKTOP_ACCEPTANCE = PARTIAL
RELEASE_DESKTOP_ACCEPTANCE = BLOCKED
FULL_PRODUCT_ACCEPTANCE = PARTIAL
INDEPENDENT_REVIEW = PASS          # 独立审计已执行，发现项已修并二次复核
OPEN_CRITICAL = 0
OPEN_HIGH = 0                      # 审计确认的 High/Medium 已修；最终 GUI 未重验单列为 BLOCKED
OPEN_MEDIUM = 0
OPEN_LOW = 6                       # 见 25-known-limitations.md（非安全/非阻断）

FINAL_CANDIDATE_IDENTITY = PARTIAL # 源码/binary 身份一致，但最终候选 GUI 证据缺失
LOCAL_MAIN_INTEGRATION = NOT_MERGED_GATES_INCOMPLETE
POST_INTEGRATION_VERIFICATION = NOT_RUN
WORKTREE_AND_ARTIFACT_CLEANUP = PARTIAL

CLEANUP_MACOS_DAILY_USE_READINESS = NOT_READY
CLEANUP_CENTER_R7_CLOSURE = NOT_CLOSED
CLEANUP_CENTER_OVERALL_CLOSURE = NOT_CLOSED

LONG_RUNNING_STABILITY = DEFERRED_BY_USER
LONG_RUNNING_STABILITY_BLOCKS_INTEGRATION = NO
LONG_RUNNING_STABILITY_BLOCKS_MODULE_CLOSURE = NO

PUSHED = NO
TAGGED = NO
RELEASED = NO
INSTALLED = NO
REAL_USER_FILES_DELETED = NO
REAL_USER_APPLICATIONS_UNINSTALLED = NO
REAL_SYSTEM_SETTINGS_MODIFIED = NO
```

## 阻塞说明

1. **外部阻塞**：2026-12-30 01:05 本机进入 macOS 锁屏（`frontmost pid=560 name=loginwindow`，屏幕显示用户密码输入框）。未尝试猜测/绕过密码；因此最终候选的 Debug/Release GUI 验收无法执行。此前 pre-final 构建（二进制 SHA 记录在各证据中、工作树 dirty）已完成 R7-SCOPE 33/33、R7-MEMORY 13/13、R7-REAL 20/21（脚本 bug 已修）等真实 GUI 验收。
2. **范围未闭合**：R2.3 完整 36 场景、R3–R6 Debug+Release 历史全景、全部负控/故障注入、完整视觉矩阵未在最终候选全部重放；按规范未虚构 PASS。
3. 机器可读结论中的 `NOT_RUN_FINAL` / `PARTIAL` / `BLOCKED` 是真实状态；只有所有必要条件真实通过才可输出 READY/CLOSED。
