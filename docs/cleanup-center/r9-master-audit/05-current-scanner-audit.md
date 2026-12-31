# 05 现有扫描器审计

审计对象：`crates/muxlayer-cleanup`（34,261 行）+ `src-tauri/src/cleanup`（12,721 行）+ 前端扫描协调器。

## 1. 逐问题回答（要求 7.1 的 20 问）

| # | 问题 | 结论（证据） |
|---|---|---|
| 1 | 遍历目录方式 | 开发扫描 discovery/sizing 用 `walkdir::WalkDir`（`scan.rs:311,452`）；磁盘扫描用递归 `std::fs::read_dir` + `symlink_metadata`（`disk.rs:886-1055`）；dupes 用 `VecDeque` 手写栈 + `symlink_metadata`（`dupes.rs:962`）；large 同样手写遍历；Python 资产用 `WalkDir` 深度 8（`ecosystem.rs:1096`）；每种资产树快照用 `rustix` fd 相对 `statat`（`tree_unix.rs:127`）。**没有任何 `getattrlistbulk`/`FindNextFileEx` 原生批量枚举。** |
| 2 | 是否大量逐文件 metadata | 是。`size_project` 对每个文件 `entry.metadata()`（`scan.rs:495`）；`disk.rs` 对每个目录项 `symlink_metadata`（`disk.rs:954`）；`tree_snapshot` 对每个项 `statat`（`tree_unix.rs:143`）；`accounting::summarize_dir` 对每个文件 `entry.metadata()`。整盘实测 `metadataLookups=4,354,318`（3.5M 文件/708k 目录）；开发扫描 `entriesSized=1,142,877` 对应逐文件 lstat（叠加 discovery 683,018）。 |
| 3 | 每个文件被访问多少次 | 开发扫描：发现 1 次（readdir/d_type），sizing 1 次（lstat），若在 Node/Python/Swift 项目内再被资产 `tree_snapshot` 1 次（`statat`），Python 项目再被缓存搜索 walk 1 次；Rust 项目 target 内文件再被 profile 树快照/`dir_stats` 1 次以上（`bundle` 一次 + incremental 快照一次 + 根文件统计）。磁盘扫描/智能/重复各自独立扫描再各访问 ≥1 次。**同一文件在一次“全盘扫描”中常见 2–5 次元数据访问。** |
| 4 | 一个目录最多重复遍历 | 开发扫描：discovery 1 次 + sizing 1 次 + 每个资产树快照（`node_modules`、`.next/cache` 等每个再 1 次）+ Python 缓存搜索 1 次 + Rust profile bundle/incremental/roots 多次；`walk_package` 内 package 目录整棵统计 1 次；智能清理对 `~/Library/Caches/*` 每个目录 `summarize_dir` 1 次 + 应用日志 `WalkDir` 1 次 + 残留/安装包目录读取。整盘协调器再单独跑磁盘/大文件/重复/开发/智能，重复目录可被遍历 3–8 次。 |
| 5 | 是否存在二次/三次递归 | 是。开发扫描至少 discovery + sizing 两遍完整递归；Python 第三遍；资产第四遍；Rust target 在 sizing 中已整棵遍历后又做 `tree_snapshot`/`dir_stats`；磁盘扫描后又由智能清理独立遍历 `Library` 缓存/日志；全盘协调器把磁盘、开发、智能分阶段串行。 |
| 6 | 项目发现后是否重新统计整个项目 | 是。`discover_root` 只收集 markers；Phase 4 `size_project` 对每个项目从根重新 `WalkDir` 并逐文件 lstat（`scan.rs:1330-1414`）。 |
| 7 | 父/嵌套项目是否重复处理 | `size_project` 通过 `nested_exclude` 排除嵌套项目路径（`scan.rs:1310` 构造），workspace 成员合并到根（`scan.rs:1290` 左右）；但 hardlink 去重只在**单个项目内**（`seen_inodes` 局部变量），跨项目共享的硬链接会重复计数；`analyze_project_assets` 的 `tree_snapshot` 也各自独立，资产间/资产与项目总字节重叠（如 Rust profile 与 incremental）。 |
| 8 | Git 仓库是否反复执行外部命令 | 是。`discover_worktrees_parallel` 每个仓库执行 `git rev-parse --git-common-dir`、`git worktree list --porcelain -z`（失败再 plain）、可选 `git ls-files --stage`、`git status --ignored -z`、`pick_base` 内 `rev-parse`/`symbolic-ref`、`determine_integration` 内 `merge-base`/`cherry`/`rev-parse`（`worktree.rs:525-670,716-1030`）。整盘 dev 扫描实测 `subprocessCommands=1175`（Rust cargo metadata 635 + git + 工具版本探测），真实 HOME 96 个仓库/106 worktree 的 worktrees 阶段 1.66 s（有缓存因素）。 |
| 9 | Rust 项目识别实际执行什么 | 每个 `Cargo.toml` 执行 `cargo metadata --format-version 1 --no-deps --offline --manifest-path ...`（`rustmod.rs:921-950`，10 s 超时，环境清洗，pinned toolchain 额外 `cargo --version`）。635 个 Cargo.toml → `metadataMs=12,495ms`（并发 2），6 个失败；workspace 成员合并后 47 个 Rust 项目。 |
| 10 | 各模块是否独立全量扫描 | 是。磁盘分析、开发扫描、智能清理、重复/大文件（无快照时）、应用、残留、启动项各有独立遍历/API；磁盘共享快照只被 large/dupes 复用，且仅保存 ≥256 KiB 文件。 |
| 11 | 是否共享已有扫描结果 | 有限的共享：磁盘扫描构建内存 `ScanSnapshot`，large/dupes 通过 `scan_*_from_snapshot` 复用（`large.rs:773`、`dupes.rs:1362`），前提是阈值 ≥256 KiB 且快照完整；开发扫描/智能清理/应用扫描完全不共享该快照。 |
| 12 | 是否持久化文件索引 | 无文件级持久化索引。只持久化开发扫描的展示快照 JSON（`cleanup_scan_snapshots`）与历史/隔离记录；共享文件快照只在进程内存，且磁盘重扫会清空（`diskj.rs:219`）；重启后共享快照为空。 |
| 13 | 是否支持真实增量扫描 | 否。仅有内存共享快照的“计划-提交式刷新”（`snapshot.rs:1102`）：基于目录 mtime/ino 判断目录是否重枚举，对未变目录的**已记录文件（≥256 KiB）**逐个 lstat 检测 size/mtime/ctime/ino；`<256 KiB` 文件不记录也不跟踪；基线总量不更新；无常驻 watcher/FSEvents/USN；重启丢失。 |
| 14 | 是否支持文件变化监听 | 否。无 FSEvents、无 `ReadDirectoryChangesW`/USN、无 inotify；只有用户手动刷新/重扫。 |
| 15 | 是否存在过期缓存复用 | 前端 store 有请求序号保护（R8 修复）与 stale 标记；后端开发快照以 `scanner_version/rules_fp/roots/keep_days` 校验并标 stale 只读；共享快照以 `generation + scope fingerprint + min_record_bytes` 校验复用（`scope_api::reusable_snapshot`）；智能/应用/磁盘缓存均以 generation 标记 stale。未发现明显的过期数据被当成 fresh 使用，但磁盘快照重启不持久、开发历史快照不能计划。 |
| 16 | 是否存在扫描状态重复维护 | 是。`CleanupShared` 中每个模块有独立 `JobSlot`/generation；开发扫描 `ManagerState` 另有 `active_scan/current/status/generation/config_epoch`；前端 `cleanupScan` 协调器再维护 phase/state；`scan_status` 与 `JobSlot` 状态需手动同步；磁盘 `DiskNode` 树与 `ScanSnapshot` 同时维护不同口径统计。 |
| 17 | IPC 是否传输过量数据 | `scan_result_json` 序列化 `display_view`（去掉候选/资产树快照），但 `projects`（含 RustAnalysis 的 profiles+rows）和 `worktrees`（含 ignored entries）仍全量；整盘 1306 项目 + 106 worktree 的 JSON 未采样大小；`cleanup_disk_node`/`cleanup_disk_state` 每次返回树节点子集；`cleanup_scan_partial` 轮询（前端 400ms/旧版）克隆部分项目。快照写入 SQLite 为全量 JSON 文本。 |
| 18 | 前端是否重复请求完整快照 | 全盘扫描完成 `Promise.allSettled` 并行刷新 9 个视图（`cleanupScan.ts`），每页进入还可能单独加载；概览 R8 已改为摘要 (`smart_summary`)，但 `loadScanResult`/`loadDiskState`/`loadLargeView`/`loadDupesView` 各自取完整视图。 |
| 19 | 扫描期间 CPU/磁盘瓶颈 | 实测（真实 HOME，开发扫描 60.7 s）：discovery 9.33 s（单线程 walkdir，683k 项）；metadata 12.50 s（635 个 `cargo metadata` 子进程 + 版本探测）；sizing 12.52 s（1.14M 项逐文件 lstat，并发 2）；worktrees 1.66 s；analysis 18.52 s（资产 tree_snapshot + Python walk + git 状态 + Rust profile 分析）；global 2.33 s。整盘磁盘分析（`/`，101.2 s）：单线程 707,913 目录、3,506,609 文件、4,354,318 次 metadata lookup，用户 CPU 3.19 s / 系统 CPU 42.25 s（系统调用主导），峰值 RSS 356 MB（`time -l`）/ 282 MB（`getrusage` 末尾）。重复扫描则以文件内容哈希与枚举为主（待 08 实测补充）。 |
| 20 | Windows 与 macOS 是否共享错误假设 | 是且严重：`platform.rs` 非 Unix 分支 `meta_dev=0, meta_ino=0, meta_nlink=1, meta_blocks=len/512`；`fsmeta.rs` 非 Unix 同样；`disk.rs` 直接 `rustix::fs::statvfs` 无法编译；`tree/fileops/fs_safety` 非 Unix 为 stub；`protection.rs` 系统前缀全是 Unix 路径；`app.rs/startup.rs/rules.rs` 全是 macOS 目录结构；Tauri 平台层非 macOS 返回不支持/空。Windows 不是“未完善”，是当前不可构建。 |

## 2. 扫描链路耗时分解（真实 HOME 开发扫描，60.7 s）

| 阶段 | 实测耗时 | 占比 | 证据 |
|---|---:|---:|---|
| discovery（`/` 根，实际仅 `/Users` 下、剪枝噪声目录） | 9.33 s | 15.4% | `stats.discoveryMs`，entries=683,018 |
| Rust 元数据探针 | 12.50 s | 20.6% | 636 probes / 1,175 总子进程（含后续 git/probe），6 失败 |
| sizing（逐项目再遍历） | 12.52 s | 20.6% | `entriesSized=1,142,877`，并发 2 |
| worktree 发现 | 1.66 s | 2.7% | 96 仓库 / 106 worktree |
| analysis（资产树快照/缓存 walk/Rust profile/git status） | 18.52 s | 30.5% | 569 candidates / 335 assets |
| 全局缓存探测 | 2.33 s | 3.8% | 14 global cache entries |
| finalize | 0.007 s | 0.01% | — |
| **合计** | **60.71 s** | 100% | 与 R8 真实 HOME 365.8 s 的差异主要来自 R8 还串行执行了磁盘/大文件/重复/智能阶段（见 08） |

说明：并行阶段（metadata/sizing/analysis）内部有并发 worker，累计工作线程时间 > wall time；上表按 wall time 计，不相加为 CPU。

## 3. 全盘扫描（EntireMac）流程与时间

- 范围解析：`scope::resolve_scope(EntireMac)` roots=`["/"]`（`scope.rs:494-515`），volume ids 取 startup 卷；不走 `/System/Volumes/Data` 以避免重复。
- 磁盘分析 `scan_disk_scope(["/"])` 实测 101.2 s：3.35M 文件 / 708k 目录 / 138,698 符号链接 / 373.5 GB 分配空间；`/System` 46.0 GB、`/Applications` 41.9 GB、`/private` 28.7 GB、`/opt` 9.0 GB、`/Library` 4.35 GB 都被遍历进“整盘”统计，但其中绝大多数不是用户可清理对象；286 次 permission denied（254 目录），`coverage.complete=false`。
- 共享快照：468,463 目录 + 109,692 个 ≥256 KiB 文件（覆盖 295.1 GB 分配空间），`recordTruncated=false`；内存峰值高（356 MB）来自 `DiskNode` 480,151 节点 + 468k 快照目录 + 3.35M 条 `seen_inodes` HashSet。
- 开发扫描：`discover_root("/")` 在 `skip_discovery_dir` 中硬编码“整盘只下探 `/Users`”（`scan.rs:250-305`），并剪枝 `HOME_NOISE_DIRS`；因此**“整个 Mac”开发扫描实际只发现 `/Users` 下项目**，且 `Applications`、`Library`、`.cargo`、`.rustup`、`.npm` 等被跳过；对开发目录位于外置卷 `/Volumes`、`/opt`、`/private` 的用户会漏扫。
- 前端全盘协调器是严格的顺序流程（`cleanupScan.ts:133-260`）：disk → large → dupes → dev → smart，每步用 300 ms 轮询等待 job 状态；后一步不能利用前一步已读到的目录项（仅 large/dupes 复用磁盘快照）。R8 真实 HOME 记录全流程 365.8 s，本轮独立实测组件耗时见 08。

## 4. 关键性能根因（按贡献排序）

1. **整盘/开发扫描无原生批量枚举且串行为主**：`scan_dir_node` 单线程对 3.5M 文件逐项 `symlink_metadata`，4.35M 次 syscall；同数据下原生 bulk-parallel PoC 在 HOME 上 31.8 s（含全部文件，2.38M 文件）对比 MuxLayer 磁盘扫描（HOME 子集？见 08 对账）。开发扫描的 sizing 同样逐文件 lstat。
2. **同一批文件被多阶段/多模块重复遍历**：全盘协调器 5 阶段串行；开发扫描 discovery+sizing+asset tree snapshot+Python walk+Rust profile snapshot；磁盘/智能/应用各自独立扫描。
3. **外部子进程开销**：真实 HOME 开发扫描 1,175 个外部命令；每个 `cargo metadata` 独立进程（635 次），即使 `--no-deps --offline` 仍需解析清单、环境清洗与 10 s 超时管理。可改为一次 `cargo metadata --no-deps` 聚合/缓存 + 静态 Cargo.toml 解析降级。
4. **过度物化与内存**：每个资产/项目目标完整 `TreeSnapshot`（含每文件 dev/ino/size/mtime/nlink/blocks）常驻 `Candidate/AssetCandidate`；整盘 `seen_inodes` 保存所有多链接文件；UI 导航树 + 共享快照双份目录表。
5. **无持久索引/变更日志**：任何重启后 full rescan；增量只能对内存快照做，且只覆盖 ≥256 KiB 已记录文件。
6. **前端/后端状态编排开销**：300 ms 轮询等待阶段结束，阶段间无并行/流水；R8 全盘扫描 5 阶段串行是 365.8 s 的结构性来源。

## 5. 结论

扫描慢不是单一函数慢，而是**架构层缺少“一次原生枚举 → 统一文件清单 → 持久索引 → 多模块共享派生”**：当前是多个模块各自走目录、逐文件 lstat、串行编排、外部进程探测。任何只优化某个循环的补丁都无法达到秒级首批结果与稳定增量目标。
