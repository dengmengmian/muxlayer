# 25 问题清单（Issue Register）

状态：CONFIRMED=源码/真实运行确认；REPRODUCED=稳定复现；SUSPECTED=有风险证据但未完全证明；BLOCKED=外部环境阻塞；NOT_REPRODUCED=本轮未复现。严重等级：高/中/低。

## 高

| ID | 平台 | 状态 | 问题 / 证据 | 根因 | 修复方向 | 回归 / 工作量 / 依赖 |
|---|---|---|---|---|---|---|
| R9-001 | Windows | CONFIRMED | `muxlayer-cleanup` Windows 目标编译失败：`cargo check --target x86_64-pc-windows-msvc` 15 errors（`rustunits.rs` Unix-only API 12 处、`disk.rs` `rustix::fs` 2 处、`rustunits.rs:31` `std::os::unix` 1 处） | Unix 假设贯穿核心 crate，`#[cfg]` 不完整 | 拆平台模块，提供 Windows 实现或 `cfg` 排除；CI 增加 windows check 门禁 | 新增 windows check CI；工作量 M-L；依赖 R9.1 架构 |
| R9-002 | Windows | CONFIRMED | 清理执行链全是 stub：`tree.rs`/`fileops.rs`/`fs_safety.rs` 非 Unix 返回 `unsupported_platform`；隔离/恢复/删除不可用且无 Windows 身份校验 | 只实现了 Unix fd 相对路径 | 实现 Windows handle-based 安全执行 + MoveFileExW 同卷隔离 + 身份复核 | 隔离夹具+恢复冲突+reparse 防逃逸；L；依赖 R9-001 |
| R9-003 | Windows | CONFIRMED | 空间/身份语义错误：`platform.rs:58`/`fsmeta.rs` 非 Unix `blocks=ceil(len/512)`（逻辑当分配）、`dev/ino=0`、`nlink=1`、flags=0、dataless=false | 用占位值满足编译而非平台实现 | 用 `AllocationSize`/`GetCompressedFileSize`/FileId/VolumeGUID/属性标志；能力不支持返回 unsupported | 真机夹具对账；M；依赖 R9-001 |
| R9-004 | macOS+Win | CONFIRMED | 扫描慢且无原生批量枚举：磁盘 `/` 101.2 s（3.5M 文件/4.35M metadata lookup，单线程）；HOME 87.1 s；PoC bulk-parallel HOME 31.8 s；dev scan 60.7 s | `walkdir`/`read_dir`+逐项 lstat；多阶段串行；无索引 | R9.1 原生枚举+有界并行；R9.2 持久索引；单次枚举多模块派生 | 基准门禁见 24；L；R9.1 优先 |
| R9-005 | macOS | REPRODUCED | **Cargo 1.98 split build-dir 项目不产生任何候选**：夹具 `[build] target-dir="my-target" build-dir="my-build"` 构建后 `my-build/debug/.cargo-build-lock` + `my-target/debug/.cargo-lock`；`has_lock`（`rustmod.rs:1051`）只认 `.cargo-lock` → `discover_profile_dirs` 返回空，项目 Idle；`scan_rust_test::workspace_custom_dirs_shared_target_and_nested_projects` 失败（禁用 sccache 后复现，非环境） | 锁文件名适配未覆盖 Cargo 1.98 拆分布局；`probe_lock`/`fs_safety_unix.rs:389,437` 同样硬编码 `.cargo-lock` | 兼容 `.cargo-build-lock`（build profile）与 target `.cargo-lock`/`.cargo-artifact-lock`；重新验证 1.90/1.94/1.95/1.98 能力表与全部 Rust 测试 | 夹具 + `scan_rust_test`/`cargo_lock_test`/`r22_*`；S-M；无 |
| R9-006 | macOS | CONFIRMED | 开发扫描重复遍历+子进程：discovery 9.33s + sizing 12.52s + analysis 18.52s；sizing 对同一项目再走 1.14M 项逐文件 lstat；analysis 为每个资产/项目树快照/Python walk；总子进程 1,175（635 grow cargo metadata + git/probes） | 每阶段独立 walk + 每资产 `tree_snapshot` 全量物化 + 每 Cargo.toml 独立进程 | 统一 Inventory/索引；cargo metadata 批量/缓存/静态解析；资产结构验证流式一次完成；git 子进程合并 | 真实 HOME 扫描 ≤15s 目标；L；R9.1/R9.2 |
| R9-007 | macOS | CONFIRMED | 全盘扫描协调器串行 5 阶段（`src/store/cleanupScan.ts:133-260`），300 ms 轮询每阶段；disk/large/dupes/dev/smart 不共享清单（仅 large/dupes 复用磁盘快照） | 模块级独立 job + 前端串行编排 | 单次扫描协调器 + 索引派生；阶段流水/取消；摘要 IPC | Desktop 验收 + 阶段计时；M-L；R9.2 |
| R9-008 | macOS | CONFIRMED | 首批有效结果延迟：Skeleton 只有在 discovery 全部完成才发出（HOME 9.33 s；目标 ≤3 s）；`/` 全盘更久 | `scan_with_observer` 在 Phase 1 完成后才 emit Skeleton；discovery 单线程 | 发现阶段流式批量 emit；先目录再校验；超时/取消 | UI 时间线测试；S-M；R9.1 |
| R9-009 | macOS | CONFIRMED | 全盘 dev 范围与 UI “整个 Mac”不一致：`skip_discovery_dir`（`scan.rs:250-305`）在 root `/` 时只下探 `/Users`，跳过 `/Applications /Library /opt /private /Volumes /usr`；HOME_NOISE 还剪 `.cargo .rustup .npm .pnpm-store .gradle .m2 .local` 等 | 噪声剪枝写死用于性能，未区分“项目发现范围/展示范围” | 统一 ScanScope 模型：明确用户数据/项目/只读参考分区；外置卷/非常规路径可配置；UI 准确披露范围 | `r8_full_disk_dev_test` + 范围夹具；M；无 |
| R9-010 | macOS | CONFIRMED | APFS clone/共享块未计量且释放高估：隔离实验 cloneB 报告 freed 64 MiB、实际可用空间变化 0；重复检测 clone 组估算 reclaimable 8 MiB 实际 0；`clone_uncertain=true` 仅免责 | `st_blocks` 无法区分 clone；purge 按 nlink 判断共享（`fileops_unix.rs:708-716`） | 原生枚举取 `ATTR_CMNEXT_CLONEID/EXT_FLAGS`；删除预检 clone 其他引用；freed 置信度/估算区间；UI 明示 | 夹具+真机；M；依赖 R9.1/R9.3 |
| R9-011 | macOS | CONFIRMED | `buildBytes` 口径 vs `cleanableBytes`：当前 HOME build 92.95 GiB vs cleanable 73.19 GiB；差异含仅按名称命中 build/target 的非可清理目录（夹具 `user_target_docs` 8 KiB 计入 build；Git 项目 `build` 0.83 GiB、Swift 0.72 GiB cleanable=0）；历史 R2.1 361.81 vs 97.23 GiB 差额 264.58 GiB 已由 R2.1 文档分解（CodeLeveler 233.78 GiB 阻塞等），但当前指标仍易误读 | `size_project` 按第一层目录名分类；`protected_bytes = build - cleanable` 混叠 deps cleanable | 指标由规则/证据输出分类：build_cleanable/build_protected/deps_cleanable/unclassified；不再用名字预算 build；文档/UI 明确口径 | 对账测试；M；R9.4 |
| R9-012 | macOS | CONFIRMED | 无持久文件索引/无真实增量/无变更监听：共享快照仅内存、≥256 KiB 才记录、无 FSEvents/USN、重启丢失；`incremental_refresh` 只 lstat 已记录文件、基线总量不更新 | 快照为展示/派生优化，未设计索引层 | 按 09/10/23 设计 SQLite 索引 + FSEvents/USN cursor + 异常回退 | 20 场景夹具；L；R9.2 |
| R9-013 | macOS | CONFIRMED | Rust incremental/ profile 与模块间空间重复与硬链接：当前 Rust incremental allocated 49.84 GB / reclaimable 35.67 GB（差 14.17 GB 为共享/保护/未知）；profile bundle shared_hardlink 43.92 GB；`size_project` 跨项目硬链接不去重（pnpm store/多项目共享）；资产 `reclaimable_bytes` 在 cleanable=false 时仍非零（Swift 770 MB） | 去重作用域不统一 + `make_tree_asset` 未按 cleanable 归零 | 全局索引按身份统一去重；`reclaimable` 仅 cleanable 时有效或拆 `potential`；共享字节单列 | 夹具+对账；M；R9.2/R9.3 |
| R9-014 | Windows | CONFIRMED | 保护语义按 Unix 路径编写：`protection.rs` 无 `%SystemRoot%/%ProgramFiles%/%ProgramData%/Registry/WinSxS/Recycle Bin` 等；Windows 上用户规则之外几乎无系统保护 | 仅面向 macOS 实现 | 平台保护清单 + 能力协商；Windows 系统路径/注册表/服务保护 | 单测覆盖；M；R9.001/R9.5 |
| R9-015 | 全平台 | CONFIRMED | 规则覆盖严重不足：Java/Kotlin/Maven/Gradle/Android、Docker/容器、AI 模型/工具、国内常用软件、Windows 开发栈、系统更新残留整类无实现；Safari/Arc 等浏览器缺；Go 无项目级规则；Swift `.build` 实测不可清理 | 规则硬编码且仅覆盖 4 生态 + 13 条智能规则 | 22 号规则引擎 + R9.4 按优先级补规则与夹具；先保证安全/共享模型 | 每规则正/反夹具；L（分阶段）；R9.4 |

## 中

| ID | 平台 | 状态 | 问题 / 证据 | 根因 | 修复方向 | 回归 / 工作量 / 依赖 |
|---|---|---|---|---|---|---|
| R9-016 | macOS | CONFIRMED | 重复引擎硬链接漏报：`enumerate_candidates` 对 `nlink>1` 直接跳过（`dupes.rs:1080` 附近）；夹具 A+A-hardlink+B 内容相同 → `groups=0, duplicateFileCount=0, candidates=1, hardlinkGroups=1`；硬链接内容副本不参与分组 | 把硬链接与重复文件互斥处理 | 每个 inode 选一个代表参与分组，其他路径作别名；组内不把同 inode 当副本 | 夹具回归；S；无 |
| R9-017 | 全平台 | CONFIRMED | 重复引擎无缓存、串行、clone 估算高估：真实 `~/Develop/app` 217k 文件扫描 6.03 s；无 hash 缓存；无 clone 检测；克隆组 reclaimable 高估 8 MiB（夹具 14/19） | 未实现缓存/并行/平台克隆属性 | 并行哈希 + 持久缓存（键含 dev/ino/size/mtime_ns/ctime_ms/algo/version）+ clone 共享语义 | 夹具+性能；M；R9.2/R9.7 |
| R9-018 | macOS | CONFIRMED | 应用卸载不完整/不执行官方卸载器：只扫 bundle + 关联目录并移入隔离区；App Store 应用 `uninstallable=false`；不处理 receipts/Keychain/SystemExtensions/PrivilegedHelperTools/LaunchDaemons；无卸载前后差分；残留 381 项仅按未安装 bundle id 判定（可能外置卷/其他用户误报） | 仅实现文件隔离模型，缺应用生命周期 | 按 17/18 补归属+官方卸载器白名单+状态细分+卸载前后快照 | 隔离应用夹具；L；R9.6 |
| R9-019 | Windows | CONFIRMED | 无任何 Windows 应用发现/卸载/残留/启动项能力 | 未实现 | R9.6 注册表/MSI/AppX/Services/Tasks/UninstallString 模型 | Windows 真机验收；L；BLOCKED 运行 |
| R9-020 | macOS | CONFIRMED | 开发资产发现/规则性能问题：Python 深度 8 walk；每个资产 `tree_snapshot` 把整棵树（含 dev/ino/blocks）存内存与候选；`TreeSnapshot` 对每文件 `statat`；Node/Python/Swift 规则文本启发式；Swift `.build` 因 `requires_network`/checkouts（实测 cleanable=0） | 设计把“验证快照”与“展示统计”耦合 | 流式验证只存摘要/哈希；按需快照；定位 Swift 阻塞原因并实现安全规则 | 性能+夹具；M；R9.1/R9.4 |
| R9-021 | macOS | CONFIRMED | 智能清理覆盖窄：仅 reverse-DNS 安装应用缓存（本轮 13 项 app_cache 2.3 GB）、5 个浏览器缓存（4.6 MB）、installers（3 项）、temp 3 项 4 KB、leftovers 5.4 GB+；`~/Library/Logs` 顶层 0 项；无通用缓存（Homebrew 当前 0 项） | 规则白名单路径少；无 bundle id 的缓存被忽略 | 规则引擎 + 共享归属 + 覆盖评估；新增前逐条安全夹具 | `r4_smart_rules_test`+真实只读；M；R9.4 |
| R9-022 | macOS | CONFIRMED | Git 跟踪的自定义 `node_modules` 仍可清理（夹具 `node_tracked_modules` cleanable=true，需重装/手动但无提示；隔离可恢复） | 资产校验不检查 Git 跟踪/手工改动/安装记录 | 增加 git tracked/untracked/手工修改检测（类似 Mole 安装记录）→ 升 L2/阻断；至少 UI 提示 | 夹具；S-M；无 |
| R9-023 | macOS | CONFIRMED | 真实磁盘扫描范围浪费与内存：`/` 扫描 3.5M 文件含 `/System` 46 GB、`/Applications` 41.9 GB、`/private` 28.7 GB；峰值 356 MB（`time -l`）；`coverage.complete=false`（286 权限错误），无可信 `unknownUnattributedBytes`（输出为 None）；72,824 云占位仅标 flags | 无扫描分层/系统排除；全量树+快照+inode 集内存；未走 platform capacity | 用户可清理区/只读参考区/系统排除区；流式索引；显式未知空间指标；Full Disk Access 指引 | 基准+coverage 测试；M-L；R9.1/R9.2 |
| R9-024 | macOS | CONFIRMED | 隔离/清除空间语义：purge clone 报告 freed 64 MiB 实际 0（见 R9-010）；移动不释放文案已区分；恢复不覆盖/跨卷拒绝正确；`volume_available_bytes` 正常（但读取不存在路径会 None，UI/调用需用存在路径） | freed 依赖 stat nlink/blocks | 见 R9-010；增加实际前后卷可用差记录 `observed_delta` 与不确定标记 | 隔离实验自动化；M；R9.3 |
| R9-025 | macOS | CONFIRMED | 冲突/不一致/数据质量：`protected_bytes` 公式混叠；`reclaimable_bytes` 未按 cleanable 归零；`large.size_bytes` 实为 allocated；`tree_snapshot.allocated` 含 symlink blocks 但不含在 reclaimable/shared（可能 allocated != sum）；`small files <256KiB` 不进入增量还是完整扫描的差异未在 UI 说明 | 字段语义/口径未统一 | 统一 Accounting 指标结构与 confidence；字段改名/文档/测试 | 对账测试；M；R9.3 |
| R9-026 | macOS | CONFIRMED | 前端/存储 IPC 与持久化：`cleanup_scan_snapshots` 存整份展示 JSON（单行），重启后 historical 只读不可计划；`project` 含 Rust profiles/rows、worktrees 含 ignored entries 全量 JSON；多个页面各自请求完整视图；全盘协调器每阶段 300ms 轮询 | UI/服务以整份对象交换 | 摘要/分页接口 + 索引查询；事件推送替代轮询；索引重启可复用 | 桌面验收；M；R9.2 |
| R9-027 | 全平台 | SUSPECTED | 安全/测试门禁不完整：`cargo test -p muxlayer-cleanup` 193 pass / 17 fail（16 环境：sccache+incremental 配置、缺 1.95/1.94 工具链、pnpm corepack 隔离 HOME 无缓存；1 产品：R9-005 split build-dir）；未见 Windows cleanup CI；前端测试 R8 记录 1138 pass 但本轮未复跑；历史 R8 桌面 365.8s 与 harness 差异未完全分解 | 测试依赖真实环境工具链/配置；缺少统一环境夹具 | CI 固定隔离 HOME/工具链/禁用 sccache；Windows runner；测试分类门禁；本轮只需保持诚实标记 | 测试矩阵；S-M；R9.001/R9.1 |

## 低 / 观察

| ID | 平台 | 状态 | 问题 |
|---|---|---|---|
| R9-028 | macOS | CONFIRMED | `startup.rs` 仅只读、不修改（符合安全）；BTM 需用户授权不调用 `sfltool`；能力矩阵已标只读/需系统设置。无问题但需持续不越权。 |
| R9-029 | macOS | CONFIRMED | 智能扫描 `trash_info` 在每次扫描 `summarize_dir(.Trash)`；应用日志每文件生成一个 SmartItem（最多 800）可能产生大量条目；`collect_temp` 对每个过期目录 `inspect_path` 递归。性能/条目膨胀风险，建议整体目录项 + 上限。 |
| R9-030 | macOS | CONFIRMED | `dupes` 跳过隐藏目录与所有 `Library`；大文件跳过 Library；用户需要的某些缓存/AI/容器目录在 Library 内可能被排除策略误伤（需按规则显式允许而非全局跳过）。 |
| R9-031 | 全平台 | SUSPECTED | 官方命令清理（pnpm/go/pip）路径白名单/复核已实现且单测通过，但本轮未在真实/隔离环境执行官方命令验证输出/退出码/真实释放；Windows 无对应。 |

## 汇总

- 高 15 / 中 12 / 低 4；其中 Windows 编译与执行、Cargo 1.98 split build-dir、APFS clone 释放高估、dupes 硬链接漏报、范围/口径问题是本轮最需先决策的项。
- 状态口径：除特别标注外均有源码路径、真实运行或隔离夹具证据；SUSPECTED 项已在文中标明未证明。
