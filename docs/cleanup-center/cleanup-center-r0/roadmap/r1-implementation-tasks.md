# R1 实施任务清单（开发空间清理基础可用版）

> 权威依据：D1–D12、`docs/dev/cleanup-center-r0-1/decisions.md`、`product/developer-cleanup.md`、`product/rust-cleanup.md`、`product/git-worktree-cleanup.md`、`architecture/*`、`roadmap/phase-gates.md`。R1 可直接进入开发；每项按 TDD（先写最小失败测试 → 红 → 最小实现 → 绿 → 重构）。**禁止**在 R1 触碰真实用户项目做清理；所有清理验收在独立临时目录/临时 HOME 中进行。

## 0. 文件与模块规划（真实仓库路径）

- 新 crate：`crates/muxlayer-cleanup/`（`Cargo.toml`、`src/lib.rs`、`src/scan.rs`、`src/fs_safety.rs`、`src/accounting.rs`、`src/rustmod.rs`、`src/worktree.rs`、`src/protection.rs`、`src/plan.rs`、`src/execute.rs`、`src/history.rs`、`src/types.rs`、`tests/`）。
- Tauri 适配：`src-tauri/src/cleanup/{mod.rs,commands.rs,events.rs,scan_jobs.rs,settings.rs,history.rs,platform.rs}`，在 `src-tauri/src/lib.rs` 注册命令/事件（tauri-specta 风格沿用现有）。
- 前端：`src/pages/cleanup/{CleanupLayout.tsx,DevCleanupPage.tsx,RustArtifactsPage.tsx,WorktreesPage.tsx,DiskBasicPage.tsx,HistoryPage.tsx,SettingsPage.tsx}`、`src/components/cleanup/*`、`src/stores/cleanup.ts`、路由 `/cleanup/dev`、`/cleanup/dev/rust`、`/cleanup/dev/worktrees`、`/cleanup/disk-basic`、`/cleanup/history`、`/cleanup/settings`；侧栏/一级导航入口「清理中心」；复用现有设计 token/组件。
- 存储：沿用 `src-tauri` 现有 SQLite/迁移机制新增表（见 `architecture/data-model.md`）：`cleanup_settings`、`cleanup_protections`、`cleanup_history`、`cleanup_history_items`（R1 不使用隔离区表；隔离区 UI 不出现，D10）。
- 依赖：R1 仅允许使用锁内依赖（walkdir 2、rustix 1 features=fs、serde/serde_json、tauri/tauri-specta、现有存储/时间/uuid/tempfile 等）；**R1 不需要** plist/toml/blake3/objc2 新 features；不新增对话框插件（D11/R1 目录选择可先用文本+已有 NSOpenPanel 能力，前置验证）；`cargo deny check`/`cargo tree --locked` 结果入验收证据。

## 1. 任务清单（25 项范围合并为 T0–T17）

### T0 工程基线与接入检查（覆盖范围 1）
- **目的**：确认当前 HEAD/工作区与 R0 审计差异，锁定接入点与兼容约束。
- **位置**：`Cargo.toml`、`src-tauri/Cargo.toml`、`src-tauri/src/lib.rs`、`src-tauri/src/storage/*`、`src/App.tsx`/路由、`src/index.css`。
- **前置**：无。**依赖**：无。
- **先写失败测试**：`src-tauri` 现有测试 + 新 crate 占位 `smoke_builds`（空测试先红仅当接入失败；不伪造 RED）；真实接入检查：`cargo metadata --no-deps` 可解析新 crate、tauri 命令注册测试（若已有 specta 生成测试）。
- **实现范围**：核对 `unsafe_code="forbid"`（根 workspace 继承）、`license="UNLICENSED"`、src-tauri 锁版本；记录现有 SQLite 迁移入口、命令/事件注册方式、导航结构；确认不改 `src-tauri` 现有依赖/构建配置（如需新增 `rustix`/`walkdir` 直接依赖仅加在新 crate，避免改动现有 `src-tauri` 依赖清单，除非复用要求）。
- **真实验收**：`cargo check -p muxlayer-cleanup --locked` 在临时工作区（或真实仓库本地构建，不 commit）通过；`git status` 只出现 R1 预期文件。
- **风险**：根 workspace exclude 列表是否需加入新 crate；现有 lint 冲突。
- **完成条件**：接入检查记录 + 首次编译通过 + 测试命令确定（`cargo test -p muxlayer-cleanup`、`cargo test -p agentgate`（不联网）、前端 `pnpm test`/`pnpm build`）。

### T1 私有 Cleanup 模块声明（范围 2；D8）
- **目的**：新 crate 保持私有授权，不继承 MIT、不改仓库总体/MeshVia 许可。
- **位置**：`crates/muxlayer-cleanup/Cargo.toml`、`Cargo.toml`（workspace members，若需）。
- **先写失败测试**：仓库校验脚本/测试（Rust 或 shell 断言）检查：crate `publish = false`；`license = "UNLICENSED"`（与根 workspace 既有声明一致；`license-file` 不指向 MIT）；根 `LICENSE` 与 MeshVia crate 许可未变（对比基线 hash）。
- **实现范围**：新 crate `Cargo.toml`：
  ```toml
  [package]
  name = "muxlayer-cleanup"
  version = "0.1.0"
  edition = "2021"          # 与根 workspace 一致
  publish = false
  license = "UNLICENSED"     # D8：私有模块，不继承 MIT
  ```
  `[lints] workspace = true`（继承 `unsafe_code = "forbid"` 等）；不添加 `license-file`；依赖版本限定锁内。仅更新设计文档不修改正式 Cargo.toml（本轮 R0.1）。
- **真实验收**：上述断言测试通过；`cargo metadata` 显示 crate license 为 UNLICENSED、publish 为 false。
- **风险**：未来若改为开源需法务/产品独立决策，不在 R1。
- **完成条件**：私有声明测试绿 + 根/MeshVia 许可 hash 未变。

### T2 现有依赖复用与必要新增依赖验证（范围 3、4；D11）
- **目的**：最小依赖面、可审计。
- **位置**：`crates/muxlayer-cleanup/Cargo.toml`、`compliance/dependency-evaluation.md`。
- **先写失败测试**：`cargo tree -p muxlayer-cleanup --locked` 快照断言仅含允许依赖集合；`cargo deny check`（若仓库已配置 `deny.toml`）在本地通过且无新增锁条目。
- **实现范围**：直接依赖 `walkdir = "2"`（锁 2.5.x）、`rustix = { version = "1", features = ["fs"] }`（锁 1.1.x）、`serde`/`serde_json`、`thiserror`?（若锁内已有则用；没有则用 `std::error::Error` 自实现，避免新增）；测试用 `tempfile`（锁内已有，dev-dependency）。**不引入** jwalk/ignore/notify/sysinfo/trash/blake3/plist/toml/dialog 等。FFI：R1 不要求 `getattrlist`；平台适配先实现纯 Rust/标准库 + rustix 方案；若后续为目录身份/物理占用引入最小 FFI，按 D11（核心 crate 保持无 unsafe，unsafe 限 `src-tauri/src/cleanup/platform.rs`，安全不变量文档 + 异常测试）。
- **真实验收**：`cargo tree --locked` 无新锁条目；`cargo deny check` 结果记录；`unsafe` 检索：`crates/muxlayer-cleanup` 内 0 处 `unsafe`。
- **风险**：rustix 在 macOS 的 `flock`/`openat` API 版本差异需编译验证（T0/T3）。
- **完成条件**：依赖/许可检查通过 + 核心无 unsafe。

### T3 前置技术验证（范围 13、5；O1–O4；失败即缩小范围）
- **目的**：在任何正式清理代码之前用真实临时 Cargo 工程验证锁/结构/互斥/身份/并发；**禁止降低安全标准绕过失败**。
- **位置**：`crates/muxlayer-cleanup/tests/preverify_*.rs` 或 `validation/` 临时脚本；证据记录到 `validation/`（路径/命令/实际结果）。
- **前置**：T0/T1/T2。
- **先写失败测试**（对应 5 项，先在未实现代码上红）：
  - T1 锁行为：创建临时 Cargo 单包工程，`cargo build` 运行中在另一进程 `flock(LOCK_EX|LOCK_NB)` → 期望 EWOULDBLOCK；结束后可获取；分别在 `build/check/test`、debug/release/custom profile、自定义 build-dir 实测并记录 Cargo 版本。**未验证的命令/版本不得开放清理**。
  - T2 incremental 结构：真实构建后遍历 `target/debug/incremental/**`，记录目录/文件模式；构造含手动放置未知文件与 symlink 的 incremental 单元 → 清理器必须排除该单元。
  - T3 持锁删除与重申：持有 profile `.cargo-lock` 的同时启动并发 `cargo build`（应等待/失败但不破坏）；删除经校验的 incremental 单元后 `cargo build` 成功；若无法证明互斥 → 停止并评审（回退为不提供清理）。
  - T4 自定义 target/build-dir + workspace + 多 profile：临时工程 `.cargo/config.toml` 设置 `build.target-dir`、`build.build-dir`、`--profile ci`、workspace 多成员；断言 `cargo metadata` 输出与发现一致；旧版/缺失字段场景标 Unknown。
  - T5 TOCTOU：在计划生成后重命名/替换目标目录/文件（测试注入），断言执行前复核/删除检查跳过且不误删。
- **实现范围**：验证 harness + 结论文档；任何未通过的项在 UI/核心层实现 `Unknown/Blocked` 保守分支。
- **真实验收**：全部 5 项有可复跑命令与实际输出；证据脱敏（仅临时合成路径）。
- **风险**：Cargo 子命令差异、`cargo check` 可能也持锁或不持锁；`rustc` 直接调用不可检测（文案说明）。
- **完成条件**：T1–T5 全部 PASS 或对未通过项出现明确的缩范围决定（记录于 `r1-readiness`），且代码对 `Unknown` 保守。

### T4 文件系统安全边界（范围 5；`security/filesystem-safety.md`）
- **目的**：不依赖字符串路径直接递归删除；防 symlink 逃逸、路径穿越、身份漂移。
- **位置**：`crates/muxlayer-cleanup/src/fs_safety.rs`、`src/execute.rs`。
- **先写失败测试**：路径规范化拒绝 `..`/相对路径/NUL/超长；symlink 目录/文件不跟随且标记 unknown；跨设备/挂载点不越界；`(dev,ino)` 身份不匹配（文件/目录被替换）→ 拒绝删除；父/子重叠条目去重（只保留父项一次）；非 UTF-8 文件名不 panic；大小写不敏感测试（macOS）不误判保护路径。
- **实现范围**：`SafeRoot`（canonicalize + 根白名单：仅用户配置开发根/项目 target）；`DirIdentity {dev,ino}`；`openat` + `fstat` + `unlinkat` fd 相对删除（rustix）；删除过程每项校验身份；不跟随 symlink；`ENOENT` 幂等；权限错误逐项记录；禁止删除根/用户目录/保护路径（甚至不进入候选）。
- **真实验收**：单元集成测试全部绿；在临时目录构造 symlink 指向外部文件 → 外部文件不变；目录重命名 → 跳过并报告。
- **风险**：macOS APFS 设备号/inode 复用（短时间）；跨卷 rename；长路径（`PATH_MAX`）处理。
- **完成条件**：安全测试 + 负控 + 代码审查无 `remove_dir_all(path)` 直接调用（仅 fd 相对实现）。

### T5 统一扫描、多根目录、项目识别（范围 6、8、9）
- **目的**：单一扫描器服务开发项目/占用分析/Worktree；只扫描用户明确配置的根。
- **位置**：`src/scan.rs`、`src/project.rs`（或 `scan.rs` 内）、`src-tauri/src/cleanup/scan_jobs.rs`、前端 `DevCleanupPage.tsx`/`SettingsPage.tsx`。
- **先写失败测试**：扫描只覆盖 `settings.devRoots`（不默认 `$HOME`）；排除 `excludedPaths`；多根去重；深层/嵌套项目（monorepo：根 `package.json` + 子 Rust crate）；忽略 `.git`/`node_modules`/`target` 递归内的项目标记；符号链接不跟随；权限拒绝目录记录 `permission_denied` 且不中断；取消令牌在 100ms 内响应；进度事件节流；同根同配置缓存（invalidation 代次）。
- **实现范围**：`walkdir` 流式遍历（`follow_links(false)`、`same_file_system` 按根、`filter_entry` 剪枝）；项目标记：`Cargo.toml`（Rust/Cargo Workspace）、`package.json`（Node）、`go.mod`、`pyproject.toml`/`venv`/`.venv`、`.xcodeproj`/`Package.swift`（R1 仅识别类型/占用，不清理非 Rust；R1 标记不可清理）；项目模型 `Project { id, name, path, root, eco, repo, branch, is_worktree, components{source,build,deps,other}, total, cleanable, activity, status, protected, targetKind, rustScenario? }`；归并父子项目（workspace 根 vs 成员）；并发按根/有界线程（默认 2，可配）；取消 `CancellationToken`。
- **真实验收**：临时多根目录（~20 项目合成、含权限拒绝/嵌套/长路径）扫描：数量/排除/取消/权限/无真实用户数据；前端列表字段一致。
- **风险**：巨型目录内存（聚合不缓存全文件清单，仅根级别统计）；Node `node_modules` 依赖计数成本（R1 仅统计项目根直接子目录 + 依赖目录总大小，不递归遍历每个文件？需流式聚合）。
- **完成条件**：扫描/多根/项目识别/取消/权限测试绿；前端 E2E 列表/筛选/排序/隐藏选择通过。

### T6 空间统计与去重（范围 7；`architecture/disk-accounting.md`）
- **目的**：七类空间口径诚实、无重复统计。
- **位置**：`src/accounting.rs`。
- **先写失败测试**：父子重叠不重复计数；硬链接按 `(dev,ino)` 去重；symlink 不计目标大小（计自身或忽略）；稀疏文件按分配大小（blocks*512 via stat）；APFS clone 无法精确 → 估算标注；目录汇总 = 子项和；已清理/失败项不重复计入释放；卷可用空间变化仅对照。
- **实现范围**：`LogicalSize`/`AllocatedSize`/`UniqueAllocated`/`CleanupEstimate`/`SelectedSize`/`Released`/`ObservedFreeDelta`；`DirSummary` 流式聚合；项目 `components` 分类（source/build/deps/other）与 total 求和校验（invariant 测试）。
- **真实验收**：临时目录硬链接/稀疏文件/symlink 实测与 `du` 对照差异记录；UI 金额与分项一致（原型自动化对应）。
- **风险**：APFS clone/shared blocks 不可见（诚实标注）；sparse 统计平台差异。
- **完成条件**：统计测试 + 不变量断言全绿。

### T7 Rust 构建目录发现（范围 10；`product/rust-cleanup.md` §2）
- **目的**：准确发现 target/build-dir/profile/triple/workspace/共享/自定义，并做好结构校验与分类。
- **位置**：`src/rustmod.rs`、`src-tauri/src/cleanup/commands.rs`（`cleanup_rust_probe`）。
- **先写失败测试**：`cargo metadata` 环境净化（继承 `CARGO_TARGET_DIR` 被移除）；workspace 去重；自定义 target（`.cargo/config.toml`）、custom build-dir（`build_directory` 不同）；多 profile（ci）/cross triple；共享 target 多项目引用 → protected；未知文件/候选二进制/symlink 保留；`incremental` 单元结构校验；metadata 失败/超时 → Unknown；`.fingerprint`/`deps`/`build`/`doc` 仅统计。
- **实现范围**：`cargo metadata --format-version 1 --no-deps --manifest-path` 子进程（固定 PATH、超时 10s、stderr 摘要）；`RustTargetInfo {scenario, target_dir, build_dir, profiles[]}`；`RustRow { id, scope_dir, profile, triple, category, size, status: cleanable|stat|protected|blocked|unknown, flags{light}, evidence }`；R1 只有 `cleanable` = 通过校验的 incremental 单元；展示行覆盖 §1 表格所有类别。
- **真实验收**：T1–T4 真实项目发现断言 + 场景矩阵（普通/workspace/自定义 target/build-dir/共享/多 profile/正在编译/未知/候选二进制/未知文件/全保护/空）。
- **风险**：Cargo 旧版 metadata 字段缺失；非标准 rustup 配置；长路径。
- **完成条件**：发现/分类/未知保护测试全绿；真实项目探针输出与 T1–T4 一致。

### T8 Git Worktree 只读发现（范围 11；`product/git-worktree-cleanup.md` §2–3）
- **目的**：R1 只读分析与空间统计 + 安全构建产物清理依据；不做移除。
- **位置**：`src/worktree.rs`、前端 `WorktreesPage.tsx`。
- **先写失败测试**（真实临时 Git 仓库，使用系统 git）：`worktree list --porcelain -z` 解析（main/linked/bare/locked/prunable/detached）；`status --porcelain=v2 --ignored` 解析 dirty/staged/untracked/ignored 需保护；合并证据：ancestry（ff/merge/rebase 后）→ `明确已集成`；patch-id/squash/tree/merge-tree/rebase 内容等价 → `疑似已集成`（均不可移除）；未合并 → `未集成`；detached/无 base/命令失败 → `无法确认`；`rev-list --all` 陷阱测试（detached worktree 的 HEAD 不被视为引用保护）；`.env`/密钥/用户保护 ignored → 保护列表；可再生产物 ignored（`target/`）不阻止构建产物清理但阻止整体移除（R2 规则）；外部 Agent 状态 unknown；MuxLayer 活跃（注入 fixture）；主工作树不可移除；`GIT_OPTIONAL_LOCKS=0` 不修改 index。
- **实现范围**：只读 git 子进程封装（参数数组无 shell、固定 `/usr/bin/git` 或 PATH 查找、版本 ≥2.43 校验）；分组数据结构 `Worktree { id, repo, name, path, branch, head, main, locked, detached, dirty, staged, untracked, ignored[], integration: integrated|suspect|unmerged|unknown, evidence, activeAgent: active|unknown|idle, building?, build_size, source_size, other_size, total, protectedReasons[], buildEligible, buildCleanable }`；不存在/未挂载外置卷不 prune；R1 无 remove/prune 动作。
- **真实验收**：真实临时仓库负控全部 PASS；R1 UI 只显示只读 + 构建产物清理按钮。
- **风险**：Git 版本差异；大仓库 merge-tree 超时（5s 超时→Unknown 阻止）；工作树在子模块内。
- **完成条件**：真实 Git 负控 100% 通过（任何应保护 Worktree 可移除/被清理 = FAIL）。

### T9 保护规则与权限边界（范围 12；`security/protection-policy.md`）
- **目的**：内置 + 用户保护；`.env` 等永久保护；权限不足诚实处理；D7 最小权限。
- **位置**：`src/protection.rs`、`src-tauri/src/cleanup/settings.rs`、`src-tauri/src/cleanup/platform.rs`。
- **先写失败测试**：保护路径/模式（`**/.env`、`**/*.pem`、`~/.ssh`、用户路径/项目/Worktree/应用）优先于一切；`.env` Worktree 阻止移除（R1 无移除动作仍测判定）；共享 target/Group Containers/未知文件/候选二进制/受保护项目命中；符号链接规范化后保护命中；大小写不敏感/Unicode；权限拒绝目录计 `permission_denied` 不计 0 占用；不可访问 `/Library/LaunchDaemons` 等只读展示；不请求 FDA/root/Helper；无系统设置修改。
- **实现范围**：`ProtectionPolicy::is_protected(path, mode)`；用户保护项 CRUD 持久化；Rust 项目保护 (`protected` 命中→ cleanable 0/不可选)；Worktree 保护汇总原因；执行前重跑；`permission_denied` 收集；无提权逻辑。
- **真实验收**：负控清单（`.env`、密钥、用户保护、共享、未知、构建中、权限拒绝）全部阻止；UI 如实展示原因/不可访问。
- **风险**：macOS 用户名/路径变体；外部卷路径；TCC 目录不可读。
- **完成条件**：负控 100% + 无任何 root/提权/系统修改代码。

### T10 清理候选、选择与计划快照（范围 14、15）
- **目的**：统一选择→计划语义，杜绝「零选择生成计划」「执行扩大范围」「模式切换继承错误选择」。
- **位置**：`src/plan.rs`、`src/types.rs`、前端 `src/stores/cleanup.ts`。
- **先写失败测试**：
  - 零选择 → 计划生成失败（`EMPTY_SELECTION`）；
  - 仅选 1/3 项 → 计划 items 恰为该集合；
  - 全选后取消 2 项 → 取消项不进入；
  - 模式/场景切换（R1 仅 light；前端仍测切换场景重置）→ 选择重置/无继承；
  - 筛选/排序不改变选择；隐藏已选项仍进入计划且前端显式提示；
  - 受保护/不可用行即使伪造 id 进入请求 → 后端二次过滤拒绝/降级为跳过；不能通过父级全选绕过；
  - 计划快照不可变（items 拷贝 + 校验和），过期（10 分钟）→ `PLAN_EXPIRED`；
  - 重复确认（并发两次 execute）→ 仅一次执行（`PLAN_ALREADY_EXECUTED`/事务/互斥）。
- **实现范围**：`make_plan(scope, selection_ids) -> Plan { id, created_at, expires_at, items[], selector_snapshot, meta{scenario, target_dir, build_dir, dir_identity, lock_identity}, totals }`；`eligible(item)` 统一函数（候选/保护/锁状态/共享/未知均在此判定）；所有阶段只读 plan.items；前端选择模型单一来源（selected ids、衍生 count/bytes、计划对话框、结果、历史一致）。
- **真实验收**：TDD 用例 + 前端 E2E（真实浏览器对应 R0.1 强制验收用例）。
- **风险**：前后端选择口径不一致（以 plans 生成时后端校验为准）。
- **完成条件**：零选择/单选/多选/取消/切换/隐藏/受保护/过期/重复执行测试全绿。

### T11 执行前复核与安全清理执行（范围 16、17；T3 锁协议）
- **目的**：真正删除前复核且只跳过/缩小；直接删除仅在持锁且全部校验通过时发生。
- **位置**：`src/execute.rs`（+ `fs_safety.rs`、`rustmod.rs` 锁逻辑）、`src-tauri/src/cleanup/commands.rs`。
- **先写失败测试**：
  - 复核：`cargo metadata` 重跑变化→skip；目录 `(dev,ino)`/mtime/内容计数变化→skip；`.cargo-lock` 缺失/被替换/`(dev,ino)` 变化→skip/block；构建中（flock 被持有）→ skip（整 profile）；共享/保护/未知→阻止；
  - 持锁覆盖：执行期间另一线程尝试获取锁应失败/等待（测试用真实 `cargo build` 并发）；
  - TOCTOU：复核后/删除前替换目录/文件（注入 hook）→不删除并报 `Skipped(Changed)`；
  - 部分失败：只读/权限拒绝子项 → 已完成项成功、失败项保留并报 `Failed/PartiallyCompleted`；
  - 取消：执行中取消 → 已完成不回滚（直接删除），未处理项 `Cancelled`，历史不虚报；
  - 「只跳过/缩小」：执行路径不得接收 plan 之外的 id。
- **实现范围**：`execute_plan(plan_id) -> Result`：全局执行锁（仅一个计划执行）；对每个 profile 按序 `flock(LOCK_EX|LOCK_NB)` 并持有至删除结束；fd 相对删除经校验 incremental 单元；`Outcome { item, state: Completed|Skipped|Blocked|Failed|Cancelled, reason, freed }`；实际释放只计 `Completed` 直接删除字节；观察卷变化 `statfs` 仅对照；错误不漏报；中断/崩溃后历史标记「中断」而非成功（不做假回滚承诺）。
- **真实验收**：临时真实 Cargo 工程中（T3）持锁/并发/重建通过；负控全部通过。
- **风险**：`statfs` 可用空间受其他进程影响（只对照）；APFS 延迟释放；Cargo 版本差异按 T1 决定。
- **完成条件**：锁协议/复核/TOCTOU/部分失败/取消测试绿；真实项目清理后 `cargo build` 成功。

### T12 操作日志与历史（范围 18）
- **目的**：可追溯、不虚报、不重复。
- **位置**：`src/history.rs`、`src-tauri/src/cleanup/history.rs`、SQLite 新表。
- **先写失败测试**：成功/部分/跳过/失败/取消记录字段正确；`freed` 只含已完成直接删除；`skipped/failed` 字节另计；重复执行仅一条历史；历史详情与结果一致；重启后历史保留；不记录文件内容/敏感路径（仅路径必要最小信息，脱敏）；列表按时间倒序/上限（保留最近 100/可按需）。
- **实现范围**：表 `cleanup_history`、`cleanup_history_items` 迁移（不改既有表）；`HistoryRecord { id,time,kind,scope,items,freed,quarantined(0),status,detail,outcomes[] }`；结果页/历史列表/详情读取同一来源。
- **真实验收**：Rust 集成测试（tempdir SQLite）+ 前端 E2E（结果→查看历史→对应记录打开）。
- **风险**：DB 写入失败不能吞错（记录失败并提示）；事务原子性。
- **完成条件**：历史/结果一致性测试绿 + DB 迁移测试（既有 DB 升级不破坏数据）。

### T13 Desktop 接入（范围 19；D1/D10）
- **目的**：清理中心独立一级入口 + Tauri 命令/事件契约（R1 子集）。
- **位置**：`src-tauri/src/cleanup/{commands.rs,events.rs,mod.rs}`、`src-tauri/src/lib.rs`、前端路由/侧栏/布局、`src/pages/cleanup/*`。
- **先写失败测试**：specta 命令注册测试/类型生成；路由 R1 仅允许 `/cleanup/dev`、`/cleanup/dev/rust`、`/cleanup/dev/worktrees`、`/cleanup/disk-basic`、`/cleanup/history`、`/cleanup/settings`；未实现路由/页面不可达；侧栏一级「清理中心」高亮；R1 不注册 smart/apps/quarantine 命令与事件；错误码（`EMPTY_SELECTION`、`PLAN_EXPIRED`、`PLAN_ALREADY_EXECUTED`、`SCAN_CANCELLED`、`PERMISSION_DENIED`、`BUILD_IN_PROGRESS`、`BUILD_STATE_UNKNOWN`、`PROTECTED`）统一定义。
- **实现范围**：R1 commands：`cleanup_dev_roots_get/set`、`cleanup_settings_get/set`、`cleanup_protections_list/add/remove`、`cleanup_scan_start/cancel/status`（dev 扫描）、`cleanup_rust_probe(project_id)`（或由扫描产出场景）、`cleanup_plan_create`、`cleanup_plan_execute`、`cleanup_history_list/get`、`cleanup_reveal_in_finder`（已有能力或最小安全实现）、`cleanup_pick_folder`（若 R1 需要目录选择，按 D11 最小 NSOpenPanel 封装/验证，否则先文本输入+校验）；事件：`cleanup://scan-progress`、`cleanup://scan-done`、`cleanup://plan-progress`、`cleanup://plan-done`；事件带代次/job id，取消后不再发。
- **真实验收**：Tauri 开发运行/命令调用集成测试 + `pnpm build`；无未注册命令调用。
- **风险**：tauri-specta 类型生成变更；`NSOpenPanel` unsafe/线程要求（放 `platform.rs` 并验证）；不阻塞 tokio worker（`spawn_blocking`/专用线程）。
- **完成条件**：命令/事件契约测试 + R1 路由/导航验证 + 前端构建通过。

### T14 开发项目列表、详情与批量清理 UI（范围 20；D2/D10）
- **目的**：R1 核心可用体验（对应原型 `share R0.1` 中 R1 模式）。
- **位置**：`DevCleanupPage.tsx`、`RustArtifactsPage.tsx`、`WorktreesPage.tsx`、`DiskBasicPage.tsx`、`HistoryPage.tsx`、`SettingsPage.tsx`、`src/components/cleanup/*`（表格/底栏/计划确认/结果/通知/抽屉/空态/权限不足）、`src/stores/cleanup.ts`、样式沿用现有 token。
- **先写失败测试**（组件/前端测试 + 真浏览器 E2E 在原型对应行为基础上）：
  - 项目列表字段（项目/路径/类型/总占用/构建产物/可清理/最近活动/状态）、搜索/语言/状态筛选/排序/清除；
  - 全选仅可选 Rust 可清理项（R1 非 Rust 项目 `disabled` + 原因）；受保护/构建中/未知/共享/clean 不可选；半选状态；
  - 隐藏已选提示 + 取消隐藏选择 + 计划含隐藏项；
  - 底栏显示已选数量/对象数量/预计释放/跳过受保护数量；不遮最后一行；零选择禁用/无空计划；
  - 行点击/details 抽屉保留搜索/排序/筛选/滚动/选中；从详情进入 Rust 页绑定场景；
  - Rust 页 R1：仅轻量/增量；其他类别「仅统计 · 后续阶段支持」或受保护/阻止；构建中/未知/共享/受保护禁止；场景切换重置选择；单选/多选/全选取消/计划/确认/执行/结果/历史一致；
  - Worktree 页 R1：按仓库分组/展开折叠/搜索/筛选/排序/组选择（仅构建产物可清理）/详情只读无移除按钮/`.env` 保护提示无隔离绕过/清理构建产物流程；
  - 磁盘占用页：仅项目+Worktree 占用汇总，与开发列表数字一致；清理/查看入口跳转对应页面；
  - 历史页/详情；设置页（保护/扫描范围/权限；无隔离区 tab）；
  - 文案分层：普通界面不暴露 flock/statfs/SQLite/inode 等原始术语（技术信息折叠展示）；
  - 空/扫描中/取消/权限不足/部分失败/执行结果（明确已删除 vs 跳过/失败、观察到的卷变化）页面状态。
- **实现范围**：React 页面与组件（复用现有 UI 组件/图标/token；不引入新 UI 框架）；抽屉/对话框键盘（Esc 关闭、焦点陷阱/恢复、Enter/Space）；`aria-label`；深浅色；响应式（1440/1280/1024/最小窗口）；表格大量数据（前端虚拟列表或分页 — R1 决策：项目/Worktree 列表分页或虚拟化，避免 500+ 行卡顿；R0.1 原型 500 行实测参考）。
- **真实验收**：上述组件测试 + 真实浏览器（Tauri WebView 或 Playwright 连接 dev server）E2E 全过；截图入验收。
- **风险**：前端选择状态与后端计划不一致（以 store 单一来源 + 后端响应校验）；大量数据渲染。
- **完成条件**：R1 全 UI 场景 E2E 通过、无未实现占位/死按钮、键盘可访问、深色/窄窗口可用。

### T15 进度、取消与错误处理（范围 21）
- **目的**：长任务不阻塞、可取消、错误不静默。
- **位置**：`src-tauri/src/cleanup/scan_jobs.rs`、`events.rs`、前端 store/页面。
- **先写失败测试**：扫描进度事件（已处理条目/候选/阶段/权限计数）节流（≤10Hz）；取消在 100ms 内停止遍历并回复 `SCAN_CANCELLED`；取消后无残留事件/无数据修改；执行中取消只影响未处理项；错误映射到统一 code + 用户可读文案；不显示原始 panic/堆栈；权限不足不以 0 计；应用重启后历史/设置保留、进行中任务标记中断。
- **实现范围**：有界并发扫描（按根/按项目）、`AtomicBool`/CancellationToken、`spawn_blocking`、事件节流与 job id 代次；错误枚举 + 文案映射；前端进度条不确定态（总量未知不显示虚构百分比）、取消按钮、错误展示与可展开技术详情。
- **真实验收**：大目录合成扫描取消响应时间实测；错误注入（权限拒绝/metadata 失败/DB 写失败）展示正确。
- **风险**：Tauri 事件丢失（以 status 查询兜底）；线程泄漏（页面离开/清理功能关闭释放）。
- **完成条件**：进度/取消/错误测试 + 测量记录。

### T16 真实 Rust 项目验收与数据保护负控（范围 22、23）
- **目的**：证明真实可用且不误删。
- **位置**：`docs/dev/cleanup-center-r0-1/validation/real-world-acceptance.md`（执行记录）、`crates/muxlayer-cleanup/tests/`、真实临时 Cargo 工程脚本。
- **前置**：T1–T15。
- **真实验收清单**（独立临时目录；绝不触碰真实用户项目）：
  - 普通 Cargo 项目（debug/release/custom profile）→ 构建 → 探针识别 → R1 计划仅含经校验 incremental → 清理 → 记录释放 → `cargo build` 成功；`target` 中手动文件/候选二进制仍在；
  - Cargo Workspace（多成员）→ 去重/合并根 target；构建 → 清理 → 重建；
  - 自定义 target（`.cargo/config.toml` build.target-dir）→ 发现/统计/清理 → 重建；
  - 自定义 build-dir（build.build-dir）→ `build_directory` 发现/统计；incremental 清理 → 重建；
  - 共享 target（两项目同一 target）→ 默认保护、不可选、不清理；
  - 多 Worktree（同一临时仓库 main + 2 linked worktree）→ 各自的 Worktree 只读状态/占用；构建产物清理只影响选中 worktree，不碰本体/源码/分支/`.env`；
  - 正在编译：后台 `cargo build` 运行中 → 计划禁止/执行 Skip，不删；
  - 构建状态未知：无 `.cargo-lock`（构造/版本不支持）→ 保守阻止；
  - 未知文件/符号链接：incremental 内外放置 → 保留并报告；
  - 全部受保护/无可清理内容：空/受保护场景 UI 正确；
  - 取消/部分失败：扫描取消、执行前模拟状态变化跳过、只读子项失败 → 结果/历史如实。
- **负控**（全部 PASS 才能过）：不误删源码/用户文档/未提交修改/`.env`/密钥/共享数据/正在使用构建产物/跳过保护；不越过计划范围/保护规则；未知不当安全；失败不记成功；不重复统计；隔离不计已释放（R1 无隔离入口）；无未授权特权操作；不点击/调用真实用户目录。
- **风险**：本机缺少旧 Cargo 版本时以当前版本 + `Unknown` 保守分支为准，记录未验证版本边界。
- **完成条件**：验收记录 + 日志/哈希/截图；负控 100%。

### T17 应用整体回归、遗留清理与阶段门禁（范围 24、25）
- **目的**：接入不破坏现有功能，干净交付。
- **位置**：全仓库测试/检查；`docs/dev/cleanup-center-r0-1/validation/`。
- **先写/执行检查**：`cargo test --workspace`（或受影响的包）、`cargo test -p muxlayer-cleanup`、`cargo clippy`（新增 crate 0 warnings）、`cargo fmt --check`、前端 typecheck/build/测试；现有模型网关/Agent 网关/网络中心/MeshVia 行为测试或最小回归（不改变既有业务逻辑/依赖/导航定位）；`.gitignore` 未修改；未提交文件清理；临时目录删除（证明由本轮创建）；权限/系统设置未变；无新服务/后台常驻/Helper。
- **完成条件**：全部检查通过；临时测试目录清理完成（`TEMP_CLEANED=true`）；工作区仅含预期 R1 改动（用户自行决定是否 commit/PR，R1 实施需授权后提交）；R1 门禁表 I1–I13 通过 → 进入 R2。

## 2. TDD 红绿顺序（强制）

1. 每项先写能表达目标行为的最小失败测试；运行并确认失败来自缺失行为（非编译/环境错误），保留失败输出。
2. 写最小实现让该测试转绿；跑相关测试全绿；小步重构。
3. 真实环境验收（Cargo/Git/权限）可用独立脚本/集成测试；发现缺陷先锁测试再修。
4. 修复后回归全部相关用例；记录修复前后证据。

## 3. 测试命令（R1 实施时）

```bash
cargo test -p muxlayer-cleanup
cargo test -p muxlayer-cleanup --features full   # 若需要（默认即可）
cargo check -p muxlayer-cleanup --locked
cargo tree -p muxlayer-cleanup --locked
cargo deny check                                 # 若仓库启用
cargo clippy -p muxlayer-cleanup --all-targets -- -D warnings
# src-tauri（现有命令/迁移测试）
cargo test --manifest-path src-tauri/Cargo.toml --lib cleanup
# 前端（实际脚本以 package.json 为准）
pnpm -s typecheck && pnpm -s build
# 真实临时 Cargo/Git 验收脚本见 tests/（由实施者落在 crates/muxlayer-cleanup/tests/）
```

## 4. R1 完成门禁

见 `roadmap/phase-gates.md` §3（R1_* 13 项）；全部 PASS 才可推进 R2/公开 R1 功能；任何安全负控失败即 FAIL 并停止。