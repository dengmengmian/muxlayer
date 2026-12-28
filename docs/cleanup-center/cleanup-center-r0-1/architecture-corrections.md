# 技术架构修正（Architecture Corrections）

> 权威设计：`../cleanup-center-r0/architecture/*`（已按本文件同步修订；`architecture-proposal.md`、`data-model.md`、`api-and-event-contracts.md`、`scanner-design.md`、`disk-accounting.md`、`rule-engine.md`、`cleanup-execution.md`、`recovery-design.md`、`platform-abstraction.md`、`macos-integration.md`、`security/filesystem-safety.md`）。R1 落地任务：`../cleanup-center-r0/roadmap/r1-implementation-tasks.md` T0–T17。

## 1. 总体架构（R1 落地形态）

```
Desktop React (src/pages/cleanup/*)
   │ tauri-specta invoke/events (R1 子集)
   ▼
src-tauri adapter (src-tauri/src/cleanup/{commands,events,scan_jobs,settings,history,platform}.rs)
   │ 现有 runtime::db_blocking / spawn_blocking / SQLite 新表 / 现有 fsutil/错误规范
   ▼
crates/muxlayer-cleanup（纯 Rust、publish=false、license="UNLICENSED"、unsafe_code="forbid"）
   scan.rs  project.rs  fs_safety.rs  accounting.rs  rustmod.rs  worktree.rs
   protection.rs  plan.rs  execute.rs  history.rs  types.rs
```

- **不新增**：常驻进程/daemon、第二套数据库、Privileged Helper、root、FDA 强制、tauri-plugin-dialog、UI 框架。
- **复用**：现有 SQLite/迁移（additive 表）、命令/事件/类型生成规范、阻塞任务范式、设计 token/组件/i18n/theme、现有 session_host 只读查询（不读消息内容、不改逻辑）。
- **平台适配**：`PlatformOps`/`platform.rs`；R1 仅 macOS；核心安全 Rust；D11 最小 FFI 单独边界（R1 不默认要求）；Windows/Linux 仅边界设计，不声称可用。

## 2. R1 能力与范围（决定模块职责）

| 模块 | R1 实现 | 明确不做（R1） |
| --- | --- | --- |
| 扫描/项目 | 多开发根、排除、只扫描配置根；项目发现（Rust 完整；Node/Go/Python/Swift 识别与占用）；流式聚合、有界并发 1/2/4、取消、进度节流、权限拒绝统计 | 全盘/系统扫描、智能清理 `$TMPDIR`/日志、持久索引、FSEvents |
| Rust | `cargo metadata --no-deps` 环境净化/超时；workspace 去重；target/build-dir 自定义；profile/triple；共享 target 保护；incremental 结构校验；其余仅统计；12 场景状态 | fingerprint/deps/build/doc 清理；标准/完整/自定义模式 UI；旧工具链；完整清理/容量 |
| Worktree | 只读 Git（porcelain -z、status v2 ignored、合并证据三级、base 优先本地/remote HEAD、无 `rev-list --all`、`GIT_OPTIONAL_LOCKS=0`、git≥2.43、超时→Unknown）；按仓库分组；构建产物清理复用 Rust 锁协议 | 移除 Worktree、prune、删除分支、hooks 执行、构建缓存复用 |
| 计划/执行 | 单一选择源；不可变计划快照；eligible 统一；零选择拒绝；10 分钟过期；一次执行；复核仅跳过/缩小；持锁删除 incremental；fd 相对删除+身份核对；全局执行互斥 | 隔离区/恢复 UI/R1 无隔离表写入；跨卷/废纸篓；回滚承诺；Worktree 移除执行 |
| 历史/设置 | `cleanup_history`/`cleanup_history_items`/`cleanup_protections`/`cleanup_settings`；保护规则内置+用户；开发根/排除/保留期/并发；只读设置权限页说明 | 隔离区表写入、应用/MCP/启动项设置、自动清除 |
| UI | R1 路由/导航（开发清理项目、Rust、Worktree、磁盘占用、历史、设置、结果）；批量/隐藏/半选/底栏/详情/对话框/未知/权限/部分失败/深色/响应式/键盘；前端分页或虚拟化决定 | 智能清理/应用卸载/隔离区/全盘可视化/大文件/重复/占位 |

## 3. 统一选择与计划模型（前后端一致）

- 前端：`selectedIds`（唯一选择源）→ 派生 eligible/count/bytes/显示；任何筛选/排序/模式/场景变化显式处理（隐藏已选展示+可取消；切换模式重置）；所有阶段只读 plan。
- 后端 `plan_create`：后端重新计算 eligible（保护/锁/共享/未知/结构校验），拒绝空选择（`EMPTY_SELECTION`）与无效 id；生成不可变快照 `Plan`（items + meta + selectorSnapshot + expiresAt + confirmToken）。
- `plan_execute`：验证 planId/token/过期/未执行；全局互斥；执行前复核（metadata、目录身份、锁、保护）→ 只跳过/缩小；按 profile 持锁并删除；结果 outcomes 只针对快照 items；结果/历史同源写入。
- 状态集合：Pending/Running/Completed/PartiallyCompleted/Skipped/Blocked/Failed/Cancelled/RecoveryRequired（预留）；指标：processed/deletedCount/quarantinedCount(0)/freed/deletedKnownBytes/observedDiskDelta/skipped/failed（数量+字节）/quarantinedBytes；失败/跳过不计释放；取消已完成不回滚。

## 4. Rust 构建锁与并发模型（R0.1 核心修正）

- **证据**：R0 V2 本机实测 `RUNTIME_VERIFIED`：Cargo 构建期间 `<profile>/.cargo-lock` flock 持有（非阻塞 EWOULDBLOCK errno 35），结束后可获取。其他 Cargo 版本/子命令/profile/build-dir/跨平台/直接 rustc/IDE 构建 → `UNKNOWN`，R1 前置 T1 验证；未验证命令/版本不开放清理。
- **R1 协议**：
  1. 扫描状态仅快照，不复用为执行依据；
  2. 执行前重跑 `cargo metadata` + 目录 `(dev,ino)`/计数/mtime + `.cargo-lock` 打开并核对 inode；
  3. 按 profile 固定顺序 `flock(LOCK_EX|LOCK_NB)` 获取并**持有到该 profile 删除结束**；获取失败 → 该 profile `Skipped(Blocked: build_in_progress)`；
  4. `.cargo-lock` 缺失/非普通文件/身份变化/打开失败 → `Unknown` 阻止；不得由「无锁=未构建」推断；
  5. 每个 profile/triple/profile 目录分别处理（不假设单锁覆盖全 target）；
  6. 工具链/子命令未验证 → 保守阻止并说明；
  7. 非 Cargo 构建进程不可由锁推断 → 文案不声称覆盖；
  8. 计划过期（默认 10 分钟）/状态变化 → 重新生成；
  9. fd 相对删除 + 每项身份核对防 TOCTOU/目录替换；不一致 `Skipped(Changed)`；
  10. 全局同时一计划执行；同一 profile 与另一计划互斥。
- **incremental 结构校验**：仅允许经 T2 真实构建验证的目录/文件模式；出现 symlink/未知/用户文件/非预期子目录 → 整单元保留；不递归删 `incremental/` 本身；白名单验证失败则 R1 不提供 incremental 清理并重新评审（禁止降低标准）。
- **共享 target**：多项目/workspace 同一路径 → `shared=true` 默认保护；`CARGO_TARGET_DIR` 环境共享不自动处理；共享 target 不被单项目勾选放行。

## 5. Worktree 证据与操作边界

- 三级证据模型（`integration: integrated|suspect|unmerged|unknown`；`evidence.type` 记录 ancestry/patch-id/squash/tree/merge-tree/diff-tree/cherry/none + baseRef + text）；仅 `integrated`（祖先关系）在 R2 可推荐移除；suspect 仅人工审查（不默认、不提供移除按钮）；未知/失败/超时 → unknown 阻止。
- 状态字段：main/locked/detached/dirty/staged/untracked/ignored[{regen|protected}]/userProtected/submoduleIssue/registrationIssue/externalUnavailable/dirChanged/building/activeAgent（active|unknown|idle）。`ignored.protected>0` → 永久阻止移除；无隔离绕过；`activeAgent=unknown` → 可移除但强提示（R2），不标注空闲。
- R1 只读 + 构建产物清理；R2 移除（不使用 `--force`、不 fallback rm -rf、`core.hooksPath=/dev/null` 隔离、移除后校验分支 ref 仍存在、确认弹窗 6+ 复核项）；删分支延后/独立。

## 6. 数据模型 / 契约 / 存储 / API（R1 子集）

- 关键结构：`Project`（components/total/cleanable/activity/status/targetKind/rustScenario）、`RustScenario`/`RustRow`（flags/status/evidence/lock identity）、`Worktree`（见上）、`Plan`（冻结 items+meta selector）、`Outcome`、`Result`、`History`、`Protection`、`Settings`。
- R1 命令/事件（详见 `architecture/api-and-event-contracts.md` R0.1 节）：`cleanup_dev_roots_get/set`、`cleanup_settings_get/set`、`cleanup_protections_list/add/remove`、`cleanup_scan_start/cancel/status`（dev）、`cleanup_rust_probe`、`cleanup_plan_create/execute`、`cleanup_history_list/get`、`cleanup_reveal_in_finder`、`cleanup_pick_folder`（若需要）；事件 `cleanup://scan-progress|scan-done|plan-progress|plan-done`；取消后不再发；错误码最小集（EMPTY_SELECTION/PLAN_EXPIRED/PLAN_ALREADY_EXECUTED/CLEANUP_PLAN_ALREADY_STARTED/SCAN_CANCELLED/INVALID_ITEM/PROTECTED/BUILD_IN_PROGRESS/BUILD_STATE_UNKNOWN/DIR_CHANGED/PERMISSION_DENIED/NOT_FOUND/INVALID_INPUT/INTERNAL）。
- SQLite：`cleanup_settings`、`cleanup_protections`、`cleanup_history`、`cleanup_history_items`（沿用现有迁移机制、additive、不触碰既有表；R1 不创建隔离表/不写隔离）；历史不记录文件内容/敏感原文；DB 写失败不吞错。
- 前端：`src/stores/cleanup.ts` 单一状态（selection/plan/scan/result/history）；复用组件/token；无新 UI 框架；大数据列表分页或虚拟化（500 行实测约 3.2 s 计划弹窗作为依据）。

## 7. 空间统计、D8、D11、跨平台

- 七类口径（详见 `architecture/disk-accounting.md` R0.1 增补）：Logical/Allocated/UniqueAllocated/EstimatedReclaimable/Selected/Quarantined/ActuallyFreed；项目/Worktree/应用分项求和不变式；无重复统计/无父子重叠/硬链接去重/APFS 共享未知诚实标注/隔离与废纸篓不计已释放/观察卷变化仅对照/不可访问不计 0。
- **D8**：`crates/muxlayer-cleanup` `publish=false`、`license="UNLICENSED"`、继承 workspace lints（`unsafe_code="forbid"`）；不声明 MIT；不改根/MeshVia 许可；依赖原许可保留；`THIRD_PARTY_NOTICES.md` 仅在复制 MIT/Apache 片段时添加；R0.1 未改 Cargo.toml。
- **D11**：核心安全 Rust；`getattrlist` 等仅最小平台边界（T0 编译验证），安全不变量说明/异常测试/无法获取标未知；R1 用 rustix 安全封装，不默认 FFI；clone-id 留 R5 评估。
- **跨平台**：核心共享；平台差异经 trait/条件模块；R1 仅 macOS 验证；Windows/Linux 设计边界；执行器 Unix rustix、Windows 后续独立实现。

## 8. 文档权威顺序

1. `docs/dev/cleanup-center-r0-1/decisions.md` 与修正文档（本目录）
2. `docs/dev/cleanup-center-r0/product/{rust-cleanup,git-worktree-cleanup,smart-cleanup,application-uninstaller,user-flows}.md`、`security/*` 修订版、`roadmap/*` 修订版、`architecture/*` 修订版
3. R0 历史研究/可行性证据（保留可追溯，不修改事实）