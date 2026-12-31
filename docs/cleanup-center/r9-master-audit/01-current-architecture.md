# 01 现有架构审计

审计基线：本地 `main` `f5f870c`（R8 已合入，工作区干净）。本轮未修改任何生产代码。

## 1. 调用链（真实源码）

```text
React pages (src/pages/cleanup/*)
  → Zustand stores (cleanup.ts / cleanupScan.ts / cleanupDisk.ts / cleanupR3.ts / cleanupRecommended.ts)
  → TS API (src/lib/cleanupApi.ts / cleanupR3Api.ts)
  → Tauri commands (src-tauri/src/cleanup/commands.rs, 77 个 #[tauri::command])
  → Tauri 适配层
       manager.rs        开发扫描/计划/执行/历史/恢复
       shared.rs         跨模块共享状态（JobSlot、generation、OpGuard、共享快照）
       diskj.rs / largej.rs / dupesj.rs / smart_api.rs / apps_api.rs / startupj.rs / overview.rs
       store.rs          SQLite 持久化
  → 核心 crate: crates/muxlayer-cleanup (34,261 行，纯安全 Rust, #![forbid(unsafe_code)])
       scan.rs / rustmod.rs / rustunits.rs / ecosystem.rs / worktree.rs
       disk.rs / snapshot.rs / large.rs / dupes.rs / rules.rs / app.rs / startup.rs
       plan.rs / execute.rs / fs_safety/ / fileops/ / tree/
```

## 2. 核心数据流

1. **开发扫描** `manager::start_scan` → `spawn_blocking` → `scan::scan_with_observer`：
   - Phase 1 discovery：`discover_root` 用 `walkdir::WalkDir` 单线程遍历 roots（`scan.rs:311`），标记项目与 `.git`。
   - Phase 2 Rust 元数据探针：每个 `Cargo.toml` 执行 `cargo metadata --format-version 1 --no-deps --offline`（`rustmod.rs:881-1010`），最多 `scan_concurrency.clamp(1,4)` 并发。
   - Phase 4 sizing：对**每个项目根目录再完整遍历一次** `size_project`（`scan.rs:452`），每个文件单独 `entry.metadata()`，按第一层目录名把字节归入 `build/source/deps/other`。
   - Phase 5 worktree：`discover_worktrees_parallel`（`worktree.rs:1076`），对每个仓库执行 `git rev-parse`、`git worktree list --porcelain -z`、`git status --ignored -z`、`git merge-base`/`git cherry` 等只读 git 子进程。
   - Phase 6 analysis：`analyze_one`（`scan.rs:649`）调用 `analyze_rust`（每个 profile 再 `tree_snapshot`、`dir_stats`）和 `analyze_project_assets`（Node/Python/Swift，每种资产再 `tree_snapshot_cancellable`；Python 项目额外 `WalkDir` 深度 8 找缓存目录）。
   - Phase 6b 全局缓存：`scan_global_caches_cancellable`（Cargo/npm/pnpm/Yarn/Go/pip/uv/Xcode DerivedData）。
   - 结果写入内存 `ScanSnapshot`，`display_view` 跳过候选/树快照后序列化为 JSON 存 `cleanup_scan_snapshots`（`store.rs:874`）。
2. **磁盘分析** `cleanup_disk_scan_start` → `diskj.rs` → `scan_disk_scope`（`disk.rs:1220`）：
   - 单线程递归 `scan_dir_node`（`disk.rs:886`）；每个目录 `read_dir` 后为每个条目 `symlink_metadata`（`disk.rs:954`），不跟随符号链接、不跨挂载点、跳过系统元数据目录与 pseudo 路径。
   - 同时构建：UI 导航树 `DiskNode`、共享快照 `snapshot::SnapshotBuilder`（仅记录 ≥256 KiB 文件，`snapshot.rs:24-27`）、全局硬链接去重集合 `seen_inodes`。
   - `.app`/`.photoslibrary` 等 package 通过 `walk_package`（`disk.rs:764`）作为叶子统计，不进入共享快照。
   - 完整遍历，节点数超过 `MAX_NODES=1_000_000` 时只跳过 UI 节点物化，不中断统计。
3. **大文件 / 重复文件** 从共享快照派生（`large::scan_large_from_snapshot`、`dupes::scan_duplicates_from_snapshot`）；快照不满足最小阈值/不完整时回退直接遍历。
4. **统一全盘扫描协调器**（前端 `src/store/cleanupScan.ts:133-260`）：顺序执行 disk → large → dupes → dev → smart；每个阶段通过 300ms 轮询等待后端 job 结束，再启动下一阶段。后端各 job 独立维护 `JobSlot`、`generation`、取消标志。
5. **智能清理** `smart_api.rs` → `rules::scan_smart_cancellable`（`rules.rs:1217`）：独立扫描 `~/Library/Caches`、`~/Library/Logs`、`~/Library/Logs/DiagnosticReports`、用户 TMPDIR、浏览器 profile 缓存、`~/Downloads` 安装包、应用残留，并对每个目录单独 `summarize_dir`（`accounting.rs`）。
6. **应用 / 残留 / 启动项**：`app.rs`（`discover_apps`、`scan_associations`、`scan_leftovers`）与 `startup.rs`；均为 macOS 专属实现。
7. **计划与执行**：
   - `plan::create_plan` 只接受后端候选 ID，创建时复核身份/保护/锁/Cargo 元数据；`execute::execute_plan` 逐项执行前再次复核，通过 `tree::delete_*` / `fs_safety::delete_unit`（fd 相对、`O_NOFOLLOW`、逐文件身份复检）或 `fileops::quarantine_move`（同卷 `renameat2(RENAME_NOREPLACE)` + 搬后复检回滚）操作。
   - 文件类清理（智能/大文件/重复/应用/残留）走隔离区；开发构建产物直删；worktree 移除调用 `git worktree remove/prune`（只读校验后）。
8. **跨平台层**：`platform.rs`、`tree.rs`、`fileops.rs`、`fs_safety.rs` 用 `cfg(unix)` 选择实现；非 Unix 是保守 stub，返回 `unsupported_platform`。`disk.rs` 直接依赖 `rustix::fs`，`rustunits.rs` 直接使用 `std::os::unix`。

## 3. 状态与真相源

| 状态 | 位置 | 说明 |
|---|---|---|
| 开发扫描快照 | `manager` 内存 + `cleanup_scan_snapshots` JSON | `display_view` 不含候选，重启恢复为 `historical` 只读，不可计划 |
| 共享文件快照 | `CleanupShared.scan_snapshot`（`RwLock<ScanSnapshot>`） | 仅磁盘分析生成；large/dupes 复用；磁盘扫描启动时清空（`diskj.rs:219`） |
| 各模块 job 状态 | `JobSlot`（`shared.rs`） | 磁盘/大文件/重复/智能各自 single-flight；前端轮询 |
| 全局代际 | `CleanupShared.generation` | 规则/范围/清空后 bump，旧计划/快照失效 |
| 计划/执行 | `PlanStore` + `ExecutingState` + SQLite history | 同一时刻仅一个 `OpGuard` 文件操作 |
| 隔离区 | SQLite `cleanup_quarantine` + 磁盘隔离目录 | 恢复/清除前校验身份 |
| 规则 | 编译进 `rules.rs` / `ecosystem.rs` / `app.rs` 的 Rust 常量 | 无声明式外部规则文件；`SMART_RULES_VERSION` 用于失效判断 |

**重复状态点**：开发扫描有独立遍历/统计；磁盘分析有独立遍历/统计；重复/大文件各有独立直接遍历回退；智能清理对每个目录再统计；DiskNode 导航树与共享快照同时构建但口径不同（导航树含 package 内部字节、快照跳过 package）；`dev totals`、`disk totals`、`large/dupes counters` 是不同口径，前端未统一对账。

## 4. 现有架构的优点

- 核心 crate 纯安全 Rust，所有破坏性操作走 fd 相对 + 身份复检，拒绝非 UTF-8 路径，符号链接不跟随。
- 候选归属证据链清晰（Rust 使用 Cargo 锁/指纹/对象头/硬链接证据；Node/Python 用目录快照与保护扫描；应用用 bundle-id/entitlement/receipt/launchd 证据）。
- 保护策略“只增不减”，内置保护不可关闭；执行前复核失败只收缩不扩大。
- 历史、隔离、恢复、取消均有真实状态机与 SQLite 记录，UI 对 stale/partial/cancelled 有显式提示。

## 5. 结构性缺陷（详见 05/08/25）

1. 扫描核心没有平台原生批量枚举层：macOS 走 `walkdir`/`std::fs` 每文件 lstat；Windows 无法编译且身份/分配空间语义错误。
2. 没有持久化文件索引与系统变更日志（FSEvents/USN），每次全量重走；共享快照只在内存，重启即失效。
3. 一次“全盘扫描”由 5 个顺序阶段组成，磁盘与开发扫描各自独立遍历同一批文件；开发扫描内部又是 3–5 次遍历/资产。
4. 扫描数据模型把“性能差”藏在”多遍遍历 + 逐文件元数据 + 外部子进程 + 对所有候选资产做树快照”里，且没有单文件访问次数预算或基准门禁。
5. 全盘范围（EntireMac）与开发发现范围（仅 `/Users` + 噪声剪枝）不一致；磁盘页却包含 `/System`、`/Applications` 等非用户清理目标。
