# MuxLayer Cleanup Engine R9 — 合并版执行报告（可直接评审）

- 仓库：`dengmengmian/AgentGate`（产品名 MuxLayer，remote `muxlayer`）
- 基线：`main` `4fba70c`（含 R8 与 R9 Master Audit 资产）
- 开发分支：`cleanup-engine-r9`（未合入 main、未 push、未 tag、未 release）
- 日期：2026-12-31
- 性质：**R9.0 部分完成**。不是 R9.0～R9 Final 完整交付。未完成项在本文中明确标记，不继承审计阶段“通过”结论。

---

## 1. 最终结论

| 维度 | 状态 | 说明 |
|---|---|---|
| Implementation Status | PARTIAL | 完成 R9.0 中 3 项修复 + 6 项部分修复；R9.1～R9.8 主体未开发 |
| macOS Status | PARTIAL（实现）/ NOT_EXECUTED（真机验收） | 213 个 Rust 测试通过；真实 Desktop/真实磁盘只读/性能基准未跑 |
| Windows Status | PARTIAL（编译通过）/ BLOCKED（运行时） | Windows 目标 0 编译错误；身份、计量、执行、隔离、应用管理未实现为空/保守占位；无 Windows 环境 |
| Cross-platform Status | PARTIAL / NOT_COMPLETE | 公共扫描/索引/规则/安全架构重构未开始 |
| Automated Validation | PASS（cleanup crate + 目标前端测试） | cleanup crate 213 passed / 0 failed；tsc 通过；2 个前端测试文件 10 passed |
| Real Desktop Validation | NOT_EXECUTED | 未启动真实 Tauri Desktop |
| Performance Validation | NOT_EXECUTED | 未运行 R9 性能基准，不提供“R9 后”性能数字 |
| Data Safety | PASS（本轮范围） | 未触碰真实用户文件；所有破坏性操作仅存在于既有自动化测试的 TempDir 隔离目录 |
| Independent Review | NOT_EXECUTED | 未安排独立复审 |
| Local Main Integration | NOT_EXECUTED | 不满足集成前置条件 |
| Temporary Resource Cleanup | PASS | 本轮 `/private/tmp/muxlayer-r9-dev` 已清理 |
| Overall | **PARTIAL — 未达到 R9 完成标准** | 不能宣布 R9 完成，也不能宣布双平台发布就绪 |

### 本轮实际完成内容

1. **测试基线恢复（R9-027 部分）**
   - 定位基线失败主因：项目外层测试命令与子进程继承用户 `~/.cargo/config.toml` 的 `rustc-wrapper = "sccache"` 与 `incremental = true`，导致 sccache 拒绝增量编译、测试无 incremental session；另有 Cargo 版本硬编码与 pnpm/corepack 环境依赖。
   - 给测试中的 cargo 调用显式设置 `CARGO_BUILD_RUSTC_WRAPPER=""`、`CARGO_INCREMENTAL=1`；工具链断言改为读取当前活跃版本；`r21` pinned 测试动态选择当前已验证工具链；pnpm 隔离 HOME 无 corepack 缓存且无网络时显式打印 skip（保持可见，不伪造通过）。
2. **Cargo 1.98 split build-dir（R9-005 FIXED）**
   - 根因：`has_lock` / `probe_lock` / `open_lock_fd` / `lock_path` 全部硬编码 `.cargo-lock`；Cargo 1.98 split 布局下 build-dir profile 只有 `.cargo-build-lock`，target-dir profile 有 `.cargo-lock` + `.cargo-artifact-lock`。
   - 修复：识别三类锁文件；`probe_lock` 遍历目录内所有存在的锁，任一被占用即 `Building`，全部空闲才 `Idle`，无锁/不可读仍 `Unknown`；`cargo_lock_path` 选实际锁路径；`rustmod`/`worktree_remove` 全面改用实际锁路径。
   - 回归：`scan_rust_test`、`cargo_lock_test`、`r22_unit_cleanup_test`、`r23_hardening_test` 全部通过；真实 split build-dir 清理后重建可运行。
3. **重复文件硬链接（R9-016 FIXED）**
   - 根因：`nlink > 1` 文件整体跳过候选，只进入 hardlink groups，无法与独立同内容副本形成重复组。
   - 修复：按 `(dev, ino)` 只让一个代表参与内容比较，其余路径作为 `hardlink_paths` 别名；组内普通副本数不把别名算成独立副本；`nlink > 1` 的副本不计入 reclaimable 估算；新增 `DupCopy.hardlinkPaths` 并前端展示别名数量。
   - 回归：新增 `r5_dupes_test::hardlinked_object_grouped_with_independent_content_copy`（A + A-hardlink + B → 2 个对象一组，别名可见，reclaimable 保守）。
4. **Git 跟踪 node_modules（R9-022 FIXED）**
   - 修复：存在 `node_modules` 且位于 Git 仓库内时，只读执行 `git ls-files -z -- <node_modules>`；有跟踪文件则阻断并给出原因；检查失败（超时等）按“无法确认，保守保护”阻断；未跟踪项目保持可清理。
   - 回归：新增 `ecosystem_test::git_tracked_node_modules_is_not_cleanable_and_zero_reclaimable_when_blocked`。
5. **空间/构建口径（R9-011/013/025 PARTIAL）**
   - `make_tree_asset` 在 `cleanable=false` 时 `reclaimable_bytes = 0`。
   - `size_project` 不再仅凭目录名判定构建目录：需生态类型证据（`target`→Rust；`dist/out/.next/.nuxt/.turbo`→Node；`.build/deriveddata`→Swift；`build`→Rust/Node/Go/Python/Swift）或 Cargo 验证过的 `build_prefixes`；普通 Git 仓库里的个人 `target/`、`build/` 计入源码。
   - `protected_bytes` 改为只扣减构建域可清理字节，不再用全部 cleanable（包含 node_modules/venv）去减 build_bytes。
   - 未完成：统一 Accounting 结构、跨模块/跨项目硬链接去重、APFS clone 共享块识别。
6. **Windows 编译基础（R9-001 PARTIAL）**
   - 修复 `rustunits.rs` 的 Unix `MetadataExt` 直接调用（改用 `fsmeta::MetaExt`）；`disk::volume_info` 在非 Unix 返回 `None`。
   - `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline`：15 errors → 0 error。
   - 未完成：Windows 真实文件身份（`dev/ino` 仍为 0）、链接数（1）、分配大小（0，未知而非伪逻辑大小）、目录枚举、USN、执行/隔离/恢复（仍为拒绝破坏性操作的 stub）、保护策略、应用发现/卸载。

---

## 2. 31 项问题关闭情况

| ID | 问题 | 修复方式 | 验证结果 | 证据 |
|---|---|---|---|---|
| R9-001 | Windows 核心编译错误 | `rustunits` 改便携元数据 trait；非 Unix `volume_info` 返回 None | PARTIAL：编译通过，能力未实现 | win check 0 error |
| R9-002 | Windows 执行/隔离/恢复 stub | 未修复 | NOT_EXECUTED | 非 Unix 仍 `unsupported_platform` |
| R9-003 | Windows 身份/计量占位 | 仅停止逻辑大小冒充分配（blocks=0 未知） | NOT_EXECUTED | `fsmeta.rs` 注释与代码 |
| R9-004 | 多遍/单线程/无原生枚举 | 未修复 | NOT_EXECUTED | — |
| R9-005 | Cargo 1.98 split build-dir | 识别三类锁文件 + 遍历探测 + 实际锁路径 | FIXED | 4 个 Rust 测试 target 通过 |
| R9-006 | 开发扫描多遍历/子进程 | 未修复 | NOT_EXECUTED | — |
| R9-007 | 五阶段串行 | 未修复 | NOT_EXECUTED | — |
| R9-008 | 首批结果延迟 | 未修复 | NOT_EXECUTED | — |
| R9-009 | 扫描范围与文案 | 未修复 | NOT_EXECUTED | — |
| R9-010 | APFS Clone 释放高估 | 未修复 | NOT_EXECUTED | 仍 `clone_uncertain=true` |
| R9-011 | buildBytes 仅按目录名 | 生态证据分类 + 保护字节口径 | PARTIAL | 新测试 `personal_target_and_build...` |
| R9-012 | 无持久索引/增量 | 未修复 | NOT_EXECUTED | — |
| R9-013 | 跨模块去重/reclaimable | cleanable=false 归零 | PARTIAL | 新测试断言 reclaimable=0 |
| R9-014 | Windows 保护策略 | 未修复 | NOT_EXECUTED | — |
| R9-015 | 规则覆盖缺失 | 未修复 | NOT_EXECUTED | — |
| R9-016 | 重复文件硬链接漏报 | 每 inode 一个代表 + 别名 + 保守估算 + UI | FIXED | `r5_dupes_test` 新测试 |
| R9-017 | 重复缓存/并发/clone | 未修复 | NOT_EXECUTED | — |
| R9-018 | macOS 卸载/残留模型 | 未修复 | NOT_EXECUTED | — |
| R9-019 | Windows 应用管理 | 未修复 | NOT_EXECUTED | — |
| R9-020 | Python/Swift 性能与 .build | 未修复 | NOT_EXECUTED | — |
| R9-021 | 智能规则覆盖 | 未修复 | NOT_EXECUTED | — |
| R9-022 | Git 跟踪 node_modules | `git ls-files` 检测 + 失败保守保护 | FIXED | `ecosystem_test` 新测试 |
| R9-023 | 整盘范围/内存/未知空间 | 未修复 | NOT_EXECUTED | — |
| R9-024 | purge 释放量 | 未修复 | NOT_EXECUTED | — |
| R9-025 | 统计字段语义混叠 | protected_bytes 拆分构建域 | PARTIAL | `scan.rs` |
| R9-026 | 全量 JSON/IPC/轮询 | 未修复 | NOT_EXECUTED | — |
| R9-027 | 测试环境/Windows CI | 显式隔离 wrapper/incremental；动态工具链；pnpm 显式 skip | PARTIAL | 测试日志 |
| R9-028 | 启动项只读 | 未修改 | UNCHANGED | 保持安全边界 |
| R9-029 | 智能扫描重复遍历 | 未修复 | NOT_EXECUTED | — |
| R9-030 | Library/隐藏目录粗排除 | 未修复 | NOT_EXECUTED | — |
| R9-031 | 官方命令隔离验证 | Go 测试通过；pnpm 环境 skip | PARTIAL | `ecosystem_test` |

---

## 3. 新旧架构对比

| 项 | 状态 |
|---|---|
| 保留 | Unix fd-relative 安全执行链、计划/令牌/过期/互斥/隔离恢复机制、Cargo 能力矩阵与精细产物模型、R8 页面结构 |
| 重构 | 仅局部：Cargo 锁模型适配 1.98 split layout；build 分类改为生态证据；重复文件对象/别名模型 |
| 删除 | 无 |
| 新增 | `CARGO_LOCK_NAMES`/`cargo_lock_path`、`hardlink_paths`、Git tracked 检测帮助函数、前硬链接别名提示 |
| 旧扫描执行路径 | 仍保留（前端五阶段串行 + 各模块独立扫描）；未引入统一 Inventory/Scan Coordinator |
| 平台能力隔离 | 仅 `platform/fsmeta/disk` 的编译期隔离；Windows 能力仍为 stub |
| 索引恢复 | 无持久索引，仍为整份 JSON 快照 |
| 清理安全 | Unix 安全链未被削弱；Windows 无安全执行能力（拒绝破坏性操作） |

---

## 4. 性能前后对比

本轮未执行性能基准，因此所有 R9 性能目标均为 **NOT_EXECUTED / 未证明**：

| 指标 | R9 前（审计） | R9 后 | 状态 |
|---|---:|---:|---|
| HOME 开发扫描 | 60.7s | 未测 | NOT_EXECUTED |
| HOME 文件扫描 | 87.1s | 未测 | NOT_EXECUTED |
| 整盘扫描 | 101.2s | 未测 | NOT_EXECUTED |
| 首批结果 | 9.33s | 未测 | NOT_EXECUTED |
| 外部子进程 | 1,175 | 未测 | NOT_EXECUTED |
| Cargo Metadata | 635 | 未测 | NOT_EXECUTED |
| 峰值 RSS | 356MB | 未测 | NOT_EXECUTED |
| 无变化重检 / 增量刷新 | 不支持 | 不支持 | NOT_EXECUTED |
| 首页恢复 | 未准确测量 | 未测 | NOT_EXECUTED |

不得用审计阶段 PoC 的 31.8s 作为本轮产品性能结果。

---

## 5. 空间对账

本轮未重新执行真实只读扫描；不伪造当前用户 HOME 的精确对账数据。审计阶段结论仍然有效：
- macOS `st_blocks × 512` + 硬链接去重与 `du` 误差约 0.18%；
- APFS clone 仍被重复计入，purge 报告 freed 可能高于实际可用空间变化（R9-010/R9-024 未修复）；
- 本轮修正：`cleanable=false` 资产 `reclaimable=0`；个人 `target/build` 不再污染 build 统计；`protected_bytes` 不再混入依赖域可清理值。
- 历史 361.81 / 97.23 / 264.58 GiB 差额沿用 R2.1 文档与审计报告结论，本轮未重新核对历史原始数据。

---

## 6. 清理覆盖能力

本轮**未扩展**清理规则类别。覆盖状态仍为审计阶段：Rust 精细产物（新增 1.98 split build-dir 支持、split 布局锁语义）；Node node_modules（新增 Git tracked 保护）与少量缓存；Python venv/pycache；Go 全局缓存；少量智能系统规则。Java/Android/容器/AI/国内软件/Windows 开发栈/更多浏览器/Go 项目级规则仍缺失（R9-015/R9-021）。

| 类型 | macOS 发现 | Windows 发现 | 计量 | 安全清理 | 状态 |
|---|---|---|---|---|---|
| Rust 构建产物 | PASS | NOT_EXECUTED | PASS（Unix） | PASS（Unix） | PARTIAL（Windows 缺） |
| Node node_modules | PASS | NOT_EXECUTED | PARTIAL | PASS（Unix，tracked 保护） | PARTIAL |
| Python venv/pycache | PASS（旧） | NOT_EXECUTED | PARTIAL | PASS（Unix） | 未扩展 |
| Java/Android/容器/AI/国内软件/Windows 开发栈 | NOT_EXECUTED | NOT_EXECUTED | NOT_EXECUTED | NOT_EXECUTED | NOT_EXECUTED |

---

## 7. 软件卸载

本轮未修改应用发现、归属、卸载与残留逻辑。macOS 仍为旧的 bundle/关联目录隔离模型，未实现官方卸载器/卸载前后差分/共享组件保护；Windows 无应用发现/卸载实现。所有相关门禁 NOT_EXECUTED。

---

## 8. 测试数据

| 命令 | 结果 |
|---|---|
| `RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-cleanup --offline --no-fail-fast` | `213 passed / 0 failed`（完整运行；高负载下曾偶发 2 个测试失败，单独/再次完整运行通过，根因未定位） |
| `CARGO_BUILD_RUSTC_WRAPPER="" CARGO_INCREMENTAL=0 cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` | 0 error（2 个非 Unix 未使用函数警告） |
| `./node_modules/.bin/tsc --noEmit` | 通过 |
| `./node_modules/.bin/vitest run src/pages/cleanup/R8Fixes.test.tsx src/types/cleanup.test.ts` | 10 passed |

测试环境显式跳过（不记为通过）：
- `r21_rust_test::real_toolchains_190_194_195_198_layout_cleanup_and_rebuild`：本机仅安装 Cargo 1.90 / 1.98，缺 1.94 / 1.95；未自动安装工具链。
- `ecosystem_test::pnpm_store_prune_isolated_and_readonly_caches_never_cleanable`：隔离 HOME 无 corepack 缓存，离线无法下载 pnpm；显式打印 skip。

---

## 9. 数据安全

| 问题 | 回答 |
|---|---|
| 是否删除真实用户文件 | 否 |
| 是否修改真实项目 | 否 |
| 是否清理真实缓存 | 否 |
| 是否卸载真实应用 | 否 |
| 是否自动安装工具链 | 否 |
| 是否更改系统权限 | 否 |
| 是否误触发云下载 | 否（未扫描真实云盘数据） |
| 是否清理测试资源 | 是，本轮 `/private/tmp/muxlayer-r9-dev` 已删除 |
| 是否修改用户全局配置 | 否；仅测试子进程显式覆盖环境变量 |

---

## 10. Git 及交付状态

- 初始 main：`4fba70c`（tree `41934e33a4e4cd4749dee4f2806d1573e44b56a0`）
- 工作分支：`cleanup-engine-r9`
- 本轮提交：见 `integration-ledger.md`（提交后更新）
- 本地 main 合入：**未合入**
- push：**未执行**
- tag / release：**未执行**
- 工作区：提交后干净（docs/cleanup-center/r9 与代码一并提交）

---

## 11. 剩余问题

### 本轮必须完成但未完成（阻塞 R9 完成）

- R9.0：SQLite 1e5/1e6/5e6 benchmark、FSEvents/USN 验证、Windows 真实身份/计量/执行/隔离。
- R9.1～R9.8：原生扫描引擎、统一 Inventory/Scan Coordinator、持久索引与增量、统一 Accounting/APFS clone、规则引擎与覆盖、双平台安全执行、应用卸载归属、重复引擎缓存/并行/clone、Desktop 接入。
- R9 Final：性能基准、真实 Mac Desktop 验收、Windows 交付/验收包、独立复审、本地 main 集成。

### 本轮已修复但需在后续架构中保持

- Cargo 1.98 split build-dir 锁语义（需在 1.90/1.94/1.95/1.98 全矩阵实跑）。
- 硬链接重复文件对象模型（需接入未来索引与执行预检）。
- Git tracked node_modules 保护（需控制子进程开销与缓存）。

### 环境阻塞

- 无 Windows 真机/VM/runner；Windows 运行时验证 BLOCKED。
- 本机缺 Cargo 1.94/1.95。
- 隔离环境无法离线运行 pnpm corepack。

### 刻意保留的安全边界

- Windows 破坏性执行仍拒绝（不假装成功）。
- Windows 分配大小返回未知（0）而非逻辑大小，避免伪造计量。
- 启动项保持只读。
