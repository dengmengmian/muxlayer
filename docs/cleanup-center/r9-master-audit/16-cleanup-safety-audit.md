# 16 清理安全审计（误删/漏删/执行安全）

## 1. 安全架构现状（已确认的安全设计）

- **保护策略**（`protection.rs:154-250,385-470`）：内置系统路径、`.git/.ssh/.gnupg`、AI Agent 目录/CLAUDE.md/AGENTS.md、`.env*`、key/pem/p12/p8/jks/keystore/credentials 等只增不减；用户规则可加保护/排除/app；路径规范化为字典序+canonical 变体，大小写不敏感组件匹配（APFS 默认大小写不敏感）。
- **执行安全**：
  - `fs_safety_unix.rs` / `tree_unix.rs`：从根逐级 `openat(O_NOFOLLOW|O_DIRECTORY)`，拒绝符号链接中间组件与非 UTF-8；删除前逐文件 `statat` 核对 dev/ino/size/mtime/nlink/blocks；目录删除前重查身份与空目录；取消安全。
  - `fileops_unix.rs`：隔离移动前复核路径、身份、目录树快照、同卷 `statfs`；`renameat2(RENAME_NOREPLACE)`；搬后再次核对身份，失败尝试回滚；恢复拒绝覆盖已存在路径、跨卷拒绝、父目录重建只在 allowed roots 内；purge 前核对 dev/ino/kind。
  - `plan.rs` / `execute.rs`：计划创建与执行前两次复核；Rust 候选复核 Cargo 元数据、工具链 pin、tex 锁、session 快照；资产复核树快照、保护/排除；执行全局互斥 `OpGuard`、计划 TTL、confirm token。
  - worktree：主树/锁定/detached/prunable/脏/未跟踪/未知 ignored/submodule/活跃任务/未合并/集成未知全部阻断；`git worktree remove` 仅在全部校验通过时执行，prune 需显式仓库范围。
- **保护检查范围**：`path_is_protected_in_tree` 对每个候选树内每个条目再查保护策略（nested `.env` 会阻断整个 `node_modules`/venv/缓存），是本轮夹具验证到的强保护。

## 2. 本轮隔离验证证据

### 2.1 误判夹具（`/private/tmp/muxlayer-r9-fixtures/fp`，只读扫描）

| 场景 | 结果 | 判定 |
|---|---|---|
| Git 仓库中的个人文档目录 `target/important-thesis.docx` | 项目识别为 Git；`buildBytes=8192` 但 `cleanable=0`、无 candidate | 不误删；但 `build` 指标虚高（口径问题） |
| Node 项目里的用户 `build/keep-manual.txt`、Git 跟踪 `dist/app.js` | build 8 KiB 仅计入指标；无任何 candidate | 不误删（规则不碰 `dist`/`build`） |
| Git 跟踪的自定义 `node_modules/custom-patch/index.js` | 生成 `node_modules` 资产：`cleanable=true`、`requires_reinstall=true`、`defaultSelected=false` | **风险提示**：不会默认选，但手动可选中并移入隔离区；未检测“受 Git 跟踪的自定义依赖”，建议 L2 标注/默认禁止或提示“包含受跟踪文件” |
| `node_modules/dep/.env` | 资产 `cleanable=false`，原因“包含受保护内容：环境变量/密钥文件” | 正确保护 |
| `.next/cache/nested-repo/.git` | 资产 `cleanable=false`，原因包含 Git 管理目录 | 正确保护 |
| Python `.venv/.../.env` | `.venv` 资产 `cleanable=false`，原因包含密钥 | 正确保护 |
| `target/user-docs`、`target/debug/incremental/keep/notes.txt`（非真实 Cargo 布局） | Rust 项目解析成功但 `cleanable=0`、无 candidate | 不误删用户放进 target 的文件 |
| `node_modules` 内含指向外部 `OUTSIDE_SECRET.txt` 的符号链接 | 资产可清理（4 KiB）；实际 `quarantine-probe` 移走/恢复/清除整个 `node_modules` 后，外部 `OUTSIDE_SECRET.txt` 仍存在且内容完整，freed=4096 | 不跟随符号链接，安全 |

### 2.2 隔离区/恢复/清除（见 14 号文档表）

- 硬链接：freed 0 / shared 64 MiB，正确；
- 稀疏：allocated 0 / logical 128 MiB，freed 0，正确；
- APFS clone：**报告 freed 64 MiB，实际 available 变化 0**（物理块仍被其他 clone 占用）——释放统计高估；
- 普通目录：报告 6 MiB，实际 6 MiB，正确；
- 恢复：原路径存在时不覆盖、父目录重建受 allowed roots 限制（测试覆盖于 `r3_fileops_test`、`fs_safety_test`）。

### 2.3 自动化测试结果（`cargo test -p muxlayer-cleanup --offline --no-fail-fast`）

- 28 个测试二进制/30 个 target：**193 passed / 17 failed / 0 ignored**。
- 分类（逐条核对 panic 原因）：
  - **环境失败 16**：`pnpm_store_prune...`（隔离 HOME 下 corepack 无法联网下载 pnpm）；`pinned_toolchain_config_change...` 与 `project_rust_toolchain_file...`（本机只有 1.90/1.98，缺测试假定的 1.95.0）；`r22_unit_cleanup_test` 8 个 + `rust_profile_test` 5 个（用户 `~/.cargo/config.toml` 设 `rustc-wrapper=sccache` 且 `incremental=true`，测试触发 “sccache: incremental compilation is prohibited”）。
  - **产品缺陷 1**：`scan_rust_test::workspace_custom_dirs_shared_target_and_nested_projects` 在禁用 sccache 后重跑，暴露 Cargo 1.98 split build-dir 下 profile 发现失败（`.cargo-build-lock` 未被 `has_lock` 识别）——不是环境问题，见 25/R9-005。
- 通过的测试覆盖：保护策略、plan/execute、fs_safety、tree 删除 symlink/硬链接/变更、fileops 隔离恢复、smart rules、disk、dupes、large、startup、scope/snapshot 增量、node 上限、worktree、Rust 构建锁/重建等。
- R8 文档把 `scan_rust_test` 归入“1.94/1.95 工具链缺失”的环境失败；本轮复跑证明其中 `workspace_custom_dirs...` 是**真实 1.98 路径缺陷**，应修正 R8 归因。

## 3. 仍未消除的风险

| 风险 | 证据 | 建议 |
|---|---|---|
| Windows 全部执行/校验 stub | `tree.rs`/`fileops.rs`/`fs_safety.rs` 非 Unix 返回 `unsupported_platform`；`fileops` 无 Windows 实现；15 个编译错误 | 在 Windows 实现完整执行链前，产品必须显式禁用/隐藏清理功能，而不是只靠 stub 报错 |
| Windows 保护语义缺失 | `protection.rs` 系统前缀是 Unix 路径；无 `Program Files/ProgramData/Windows/注册表/回收站` | 平台保护策略按 platform 编译/协商，未支持能力返回明确错误 |
| clone/快照释放高估 | 14 号实验：clone 报 freed 64 MiB 实际 0 | 原生枚举记录 clone id；执行前若共享块其他引用存在，将 freed 降级为估算；UI 标注 |
| Git 跟踪的 node_modules/自定义依赖 | 夹具 `node_tracked_modules` 可清理 | 资产生成时检查 git 跟踪文件/未忽略文件与手工改动（类似 Mole 安装记录 mtime 校验），至少提升到 L2 并默认不选+明确警告 |
| Cargo 1.98 split build-dir 不可见 | 本机复现：`my-build/debug/.cargo-build-lock`，`has_lock` 只认 `.cargo-lock` | `has_lock`/`probe_lock`/plan 复核支持 `.cargo-build-lock`（build profile）与 target `.cargo-lock`，并重新跑 `scan_rust_test`；见 25/R9-005 |
| 全盘 dev 扫描范围不一致 | `skip_discovery_dir` 对 `/` 仅下探 `/Users`；丢 `/Volumes`、`/opt`、`/Applications`、`/Library` | 统一 ScanScope 语义，明确“整个 Mac”实际范围或以用户目录为准并披露 |
| 权限错误导致 partial | `/` 扫描 286 权限错误；HOME 3；UI 需准确展示不完整 | 已有 `partial` 标记；补充 Full Disk Access 引导与错误分组脱敏 |
| 高权限官方命令（pnpm prune/go clean/pip purge） | 只允许白名单 action + 路径校验 + 执行前复核；但回退/失败语义与真实释放未在隔离外验证（本轮未执行官方命令） | 保持只读默认；执行前提示网络/离线影响；输出审计日志；在隔离 fixture 验证路径/参数注入 |
| 保护列表的过宽/过窄 | `.env*` 前缀会保护 `environment.txt` 等非密钥？实际 `starts_ci(".env")` 会命中 `.environment`（偏保守，不误删）；反向 Windows 无保护 | 保留保守；增加用户可见测试/规则说明 |

## 4. 规则安全分级建议（L0–L4）

| 等级 | 定义 | 当前规则示例 | 默认策略 |
|---|---|---|---|
| L0 | 低风险、纯可再生缓存 | 工具缓存（`.next/cache`、`__pycache__`、浏览器 GPUCache） | 满足运行保护/年龄后可默认 |
| L1 | 可再生但成本高（重装/联网/构建久） | `node_modules`、`.venv`、Rust incremental、Rust profile bundle | 不默认或仅满足 stale 且环境完整；明确影响说明 |
| L2 | 依赖/安装包/关联文件，需用户判断 | 安装包 dmg/pkg、应用关联缓存、自定义/受跟踪依赖、pnpm store prune | 默认不选、逐项确认，提示共享/网络风险 |
| L3 | 重要资产（模型、虚拟环境、构建目录未知部分、工作副本、归档） | Swift `.build`（含 checkouts）、worktree（非可移除状态）、根二进制 | 强保护，需专项确认/动作，不以名称直接删 |
| L4 | 禁止普通清理 | 用户源码/文档/聊天记录/凭证/密钥/系统组件/未知归属 | 内置保护 + 执行前复核；规则引擎不可覆盖 |

规则必须携带级别与证据字段；执行器对 L3/L4 设置硬阻断，而不是仅靠 UI 复选框。
