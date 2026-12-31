# MuxLayer Cleanup Engine R9 Master Audit — 合并版报告（可直接转发评审）

- 仓库：`dengmengmian/AgentGate`（产品名 MuxLayer），本地基线 `main` `f5f870c`（R8 已合入，工作区原为干净）
- 审计日期：2026-12-31
- 范围：macOS + Windows 清理引擎全链路（扫描、空间计量、规则、安全、卸载、重复、架构）
- 方式：真实源码审计 + 外部开源项目源码对照（固定 commit）+ Apple SDK/Windows API 调研 + 独立 Rust PoC/基准 + 真实只读 HOME/整盘扫描 + `/private/tmp` 隔离夹具清理/恢复实验 + 自动化测试复跑
- 约束：未修改生产代码；未数字化清理/卸载/修改任何真实用户文件；所有破坏性操作只在 `/private/tmp/muxlayer-r9-fixtures/` 隔离夹具；无 Windows 真机/VM（运行时标 BLOCKED）。
- 本文件是 `docs/cleanup-center/r9-master-audit/00–30` 的精简合并版；完整细节见同目录分册。

---

## 1. 结论先行

1. **扫描慢的根因是架构层**：没有平台原生批量枚举、同一文件多遍遍历、大量外部子进程、全量树快照/内存树、全盘扫描 5 阶段串行、无持久索引/事件流。不是某个循环的局部优化能解决。
2. **真实实测（Apple M3 / 16 GiB / macOS 26.6.2 / APFS / release）**：
   - 真实 HOME 开发扫描 **60.7 s**（discovery 9.33 / Rust 元数据 12.50 / sizing 12.52 / worktree 1.66 / analysis 18.52 / global 2.33 s；1,175 个外部子进程，635 个 `cargo metadata`；1,306 项目/121.57 GiB/cleanable 73.19 GiB）。
   - 整盘 `/` 磁盘扫描 **101.2 s**（3,347,027 文件、708,166 目录、4,354,318 次 metadata lookup、峰值 RSS 356 MB，含 `/System` 42.8 GiB、`/Applications` 39.0 GiB 等非清理目标；286 权限错误，partial）。
   - HOME 磁盘扫描 87.1 s（2.38M 文件，RSS 115 MB）。
   - 原生 `getattrlistbulk` 并行 PoC 同 HOME **31.8 s**（2.7× 快、RSS 48.5 MB）；`~/Develop/app` 630,637 文件 3.90 s（vs MuxLayer 级单线程 std 19.26 s）。
   - 智能清理扫描 2.27 s（+应用发现 3.35 s）；应用 78 个（3.47 s）+ 残留 381 项（1.19 s）；重复扫描 `~/Develop/app` 6.03 s；大文件 5.74 s。
   - 首批有效结果延迟：发现阶段结束才发 Skeleton → HOME 9.33 s（目标 ≤3 s 未达）。
3. **空间统计**：macOS `blocks*512` + 硬链接去重与 `du` 误差 0.18%，**对“分配字节”基本准确**；但 APFS clone 未识别（隔离实验报告 freed 64 MiB，实测可用空间变化 0），`cleanable=false` 资产仍返回非零 reclaimable，`buildBytes` 按第一层目录名命中导致虚高，跨模块/跨项目硬链接去重口径不统一。
4. **历史 361.81 GiB 构建 / 97.23 GiB 可清理**：口径不同，不能相减。R2.1 历史文档已分解 264.58 GiB 差额（CodeLeveler Cargo 1.90 debug deps 233.78 GiB 等被证据阻塞、src-tauri stale CGU 约 33.5 GiB、受保护根输出/统计目录/未知 incremental/非 Rust/重复统计 23.37 GiB 等）。当前环境数据已变化（CodeLeveler 等已不存在），当前 HOME 精确对账：项目总 130,530,209,792 B（121.57 GiB）= build 99,809,075,200（92.95 GiB）+ source/deps/other；项目 cleanable **78,583,189,504 B（73.19 GiB）= Rust incremental 35.67 GB + Rust profile 38.76 GB + node_modules cleanable 4.16 GB + Python 0.00015 GB**（精确到字节）。
5. **误删/漏删**：现有安全链（fd 相对、O_NOFOLLOW、身份/树快照复核、隔离区同卷 renameat NOREPLACE、恢复不覆盖、保护只增不减）在隔离夹具中可靠；但存在真实缺陷：
   - **Cargo 1.98 split build-dir 项目完全无候选**：`my-build/debug/.cargo-build-lock`，MuxLayer `has_lock`/`probe_lock` 只认 `.cargo-lock` → `discover_profile_dirs` 返回空；`scan_rust_test::workspace_custom_dirs_shared_target_and_nested_projects` 复现（非环境问题）。R8 文档把它归为工具链环境缺失，应纠正。
   - **dupes 硬链接漏报**：`nlink>1` 文件整体跳过候选；夹具 A+A-hardlink+B 同内容 → groups=0、duplicateFileCount=0。
   - **Git 跟踪的 `node_modules` 仍可手动清理**（隔离可恢复，但无受跟踪/手工修改检测）。
   - **Swift `.build` cleanable=0**（770 MB 资产被发现但不可清理）。
   - **规则整类缺失**：Java/Kotlin/Maven/Gradle/Android、Docker/容器、AI 模型与工具缓存、国内常用软件、Windows 开发栈、系统更新残留；Safari/Arc 等浏览器；Go 无项目级规则。
   - **Windows 完全不可用**：`cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc` 失败 15 错误；非 Unix 是 stub；`blocks=len/512`、`dev/ino=0`、`nlink=1`；保护/应用/启动项/规则全是 macOS 假设。
6. **架构建议**：保留 Rust 核心 + Tauri + 现有安全执行/计划/隔离骨架；新增平台原生枚举层 → 统一 File Inventory → SQLite 持久索引（先 benchmark）→ FSEvents/USN 增量（含丢失回退）→ 统一空间口径+置信度 → 声明式+原生校验混合规则引擎 → 应用归属模型 → Windows 全链路；不引入微服务/常驻守护/内核驱动/插件运行时。

---

## 2. 真实性能数据摘要

### 2.1 原生扫描 PoC（独立 crate，语义与 MuxLayer accounting 对账一致）

| 实现 | 受控夹具 many_small 40k 文件 (中位) | 真实仓库 76k 文件 | `~/Develop/app` 630k 文件 | 真实 HOME 2.38M 文件 |
|---|---:|---:|---:|---:|
| std-serial | 110 ms | 817 ms | 19,262 ms | 109.8 s |
| std-parallel(4) | 37 ms | 623 ms | 5,327 ms | 34.1 s |
| bulk-serial (`getattrlistbulk`) | 66 ms | 287 ms | 14,730 ms | 98.7 s |
| bulk-parallel(4) | **24 ms** | **135 ms** | **3,896 ms** | **31.8 s** |
| MuxLayer 对照 | — | accounting 804 ms | — | 磁盘扫描 87.1 s |

- 四实现输出字节/文件/硬链接/符号链接完全一致；HOME 差异 ±3 文件/±16 MB 来自并发系统写入（非原子快照）。
- `os_semantics` 夹具（普通/硬链接/稀疏 32MiB/APFS clone/symlink）：allocated 16,384 B、logical 33,570,816 B、`du -sk` 16 KiB、`du -A` 32.02 MiB；clone 被计两次（物理共享未扣除）。
- 观察：真实 HOME 热缓存下并行收益 > bulk 收益（std-parallel 34.1 s ≈ bulk-parallel 31.8 s），但 bulk 把 metadata syscall 从 2.9M 降到 660k、系统 CPU 时间更低；两者应结合（原生批量 + 有界并行）。

### 2.2 MuxLayer 现有扫描实测

| 场景 | 耗时 | 关键计数 |
|---|---:|---|
| 开发扫描 HOME（release harness，并发 2，keep_days 7） | 60.7 s | 1,306 项目/96 仓库/106 worktree/569 candidates/335 assets/1,175 子进程；permissionDenied 2、metadataFailed 6 |
| 磁盘扫描 `/`（EntireMac，snapshot） | 101.2 s | 3.50M 文件枚举、707,913 目录、4.35M metadata lookup、286 权限错误、356 MB RSS；snapshot 468,463 目录 + 109,692 个 ≥256KiB 文件（295.1 GB） |
| 磁盘扫描 HOME | 87.1 s | 2.38M 文件、378,747 目录、2.92M metadata lookup、115 MB RSS、3 权限错误 |
| 智能清理 HOME | 2.27 s（+apps 3.35 s） | 379 项；selectable 8.49 GB；default 0（running_known=false 安全降级） |
| 应用发现/残留 | 3.47 s / 1.19 s | 78 应用（1 symlink 跳过）/381 残留（2 plist 解析警告） |
| 重复扫描 `~/Develop/app`（min 4 MiB） | 6.03 s | 217,654 文件、236,498 lookup、4 组/9 文件、估算 26.47 MB |
| 大文件 `~/Develop/app`（min 500 MiB） | 5.74 s | 217,654 文件、1 匹配 |

### 2.3 性能目标差距

| 目标 | 当前 | 状态 |
|---|---|---|
| 打开已有索引 ≤300 ms | 无文件索引；展示快照恢复 1–2 s（R2 主观） | FAIL/未证明 |
| 首批有效结果 ≤3 s | HOME 9.33 s | FAIL |
| 无变化重检 ≤3 s / 增量 ≤5 s | 不支持真实增量 | FAIL |
| 当前开发目录完整扫描 ≤15 s | HOME 60.7 s | FAIL |
| 取消反馈 ≤200 ms | 检查点分散，未精确测 | PARTIAL |
| 全盘扫描 | `/` 101.2 s；HOME 87.1 s；PoC 31.8 s（热缓存） | 待 R9.1/R9.2 |

---

## 3. 当前代码关键证据（源码路径）

- 遍历：`scan.rs:311 discover_root`（walkdir）、`scan.rs:452 size_project`（二次 walk + 逐文件 metadata）、`disk.rs:886 scan_dir_node`（单线程递归 + 每项 `symlink_metadata` 954 行）、`dupes.rs:962 enumerate_candidates`、`ecosystem.rs:834 analyze_project_assets`（Python depth-8 walk + 每资产 `tree_snapshot_cancellable`）、`tree/tree_unix.rs:127 snapshot_walk`（每项 statat）。
- 外部子进程：`rustmod.rs:921-950`（每 Cargo.toml `cargo metadata --no-deps --offline`）、`worktree.rs`（每仓库多次 git 命令）、`ecosystem.rs`（工具版本探针）。
- 串行协调：`src/store/cleanupScan.ts:133-260` 顺序 disk→large→dupes→dev→smart，300 ms 轮询。
- 持久化/增量：`store.rs:874 save_scan_snapshot`（整份展示 JSON，重启 historical 只读）；`snapshot.rs:24-27` 仅记 ≥256 KiB 文件、最大 400 万条；`snapshot.rs:1102 plan_incremental_refresh`（目录 mtime/ino + 已记录文件逐 lstat；无 FSEvents/USN；基线总量不更新）。
- 计量：`accounting.rs`、`platform.rs:19-76`（Windows `blocks=len/512, dev=ino=0, nlink=1`）、`fsmeta.rs:61-108` 同错误；`scan.rs` 结尾 `protected_bytes = build - cleanable` 口径混叠；`ecosystem.rs make_tree_asset` 对 cleanable=false 仍保留 reclaimable。
- 安全：`fs_safety/fs_safety_unix.rs`、`fileops/fileops_unix.rs`、`tree/tree_unix.rs`、`plan.rs`、`execute.rs`（O_NOFOLLOW fd 链、身份/树快照复核、renameat NOREPLACE、恢复不覆盖、只增不减保护）；非 Unix 全部 stub。
- 规则：`rules.rs:50-235` 13 条智能规则、`ecosystem.rs` Node/Python/Swift、`app.rs` macOS bundle/关联/残留、`startup.rs` 只读启动项。
- 测试复跑：`cargo test -p muxlayer-cleanup --offline --no-fail-fast` → **193 passed / 17 failed**；16 为环境（sccache+incremental 配置 13、缺 1.95/1.94 工具链 2、隔离 HOME pnpm corepack 无网络 1），1 为产品缺陷（Cargo 1.98 split build-dir）。

---

## 4. 隔离安全/计量实验

夹具路径 `/private/tmp/muxlayer-r9-fixtures/`（不触碰真实用户数据）：

| 场景 | 结果 |
|---|---|
| 个人文档目录名 `target/`（Git 仓库） | 无候选、cleanable=0；但 buildBytes 计入 8 KiB（指标污染） |
| Node 项目 `build/` 用户文件 + Git 跟踪 `dist/` | 无候选 |
| `node_modules` 内含 `.env` | 整个资产不可清理（保护命中） |
| `.next/cache` 内含嵌套 `.git` | 不可清理 |
| Python `.venv` 内含 `.env` | 不可清理 |
| `node_modules` 内符号链接指向外部文件 | 隔离/恢复/清除后外部文件仍存在且内容完整；未跟随 |
| Git 跟踪的自定义 `node_modules` | cleanable=true（需重装、默认不选；缺 tracked 检测） |
| Rust `target/` 中用户文件（非 Cargo 布局） | 无候选 |
| 隔离区硬链接（nlink=2） | freed=0，shared=64 MiB，实际可用空间变化 0；最后链接删除后释放 64 MiB |
| 隔离区稀疏文件（128 MiB） | allocated=0，freed=0；正确按分配块 |
| 隔离区 APFS clone | **报告 freed 64 MiB，实际可用空间变化 0**（共享块仍被原文件持有） |
| 隔离区普通目录（3×2 MiB + symlink） | 报告 6 MiB，实际 6 MiB；符号链接仅 unlink |
| dupes 硬链接内容副本 | A+A2 硬链接与 B 同内容 → 无重复组（漏报）；硬链接单独成 hardlink group |
| dupes clone 组 | 成组并估算 reclaimable 8 MiB（实际删除一份释放 0） |
| dupes 稀疏组/中间字节不同/同名不同内容 | 稀疏组估算 0；中间差异拦截；同名不同内容不误报 |

---

## 5. 外部项目与许可证（源码级，固定版本）

| 项目 | Commit / 版本 | 许可 | 可借鉴 | 不可/慎用 |
|---|---|---|---|---|
| dua-cli | `7d634139...` (2026-12-14) | MIT | `getattrlistbulk` 解析/降级、APFS clone id+ext flags、arena 树、Windows FileIdBothDirectoryInfo | 直接耦合 dua-lib；默认不做 clone 去重 |
| 2DriveScan | main tarball（CHANGELOG 0.6.0；API 不可达未获 SHA） | MIT | 批量枚举+`setiopolicy_np` 禁云下载、Rust 分片 inode 去重、LZ4 扫描存储、Hidden 未归属节点 | 仅目录 mtime 增量（>16 MiB 才补测）、无 clone 去重、XXH3 非加密哈希 |
| Mole | `ab35465b...` (2026-12-31) | GPL-3.0 | 活跃进程/手工修改/锁文件保护、clone 识别、测试密度与安全注释 | GPL 禁复制；大量 bash+外部命令；Windows 仅在独立分支（本轮网络未取到，未验证） |
| Czkawka | `08fe47e9...` (2026-12-30) | MIT（图标 CC-BY） | prehash→full hash、缓存（size+mtime，需加 ctime/inode）、硬链接替换、停止/进度 | 仅 size+mtime 缓存陈旧风险；直接删除无隔离 |
| Pearcleaner | `7724df71...` (2026-06-22) | Apache-2.0 + Commons Clause | 归属维度（bundle/team/entitlements/container/launchd）、strict 分级、Undo | Commons Clause 禁复制；名称包含/deep 模式误删风险；扫 Documents/Desktop/usr/local/private/tmp |
| WinDirStat | `e7ab3ba7...` (2026-12-27) | GPL-3.0+ | `NtQueryDirectoryFile` 批量、WOF/压缩/稀疏/reparse/cloud 处理、MFT 直读+回退、UNC 降级 | GPL 禁复制；MFT 需管理员/仅 NTFS；未公开 API 契约 |
| BCU | `30da6093...` (2026-09-08) | Apache-2.0 | Registry 32/64+MSI+AppX+Steam/Choco/Scoop 工厂、MsiExec 卸载、卸载前后快照、残留置信度（“其他应用仍引用”） | 启发式残留仍需置信度；不照搬宽松 UninstallString 执行 |
| BleachBit | `21b08f1d...` (2026-12-29) | GPL-3.0 | 声明式 cleaner XML（var/option/action/os/search/warning）、preview 与执行同源、ProtectedPath 清单 | GPL 禁复制；delete/shred 无恢复；walk.all 无界递归 |

商业产品官网（CleanMyMac/DaisyDisk/AppCleaner/WizTree/TreeSize/Revo/Geek）本轮网络抓取失败（TLS/超时），仅记录公开定位、未用于任何算法结论。

---

## 6. 问题清单（高优先级）

| ID | 平台 | 状态 | 问题 / 根因 / 修复方向 |
|---|---|---|---|
| R9-001 | Windows | CONFIRMED | 核心 crate Windows 目标 15 个编译错误（Unix-only API/rustix）；拆平台模块并进 CI |
| R9-002 | Windows | CONFIRMED | 执行/隔离/恢复全部 stub；实现 handle-based 安全执行+同卷隔离+身份复核 |
| R9-003 | Windows | CONFIRMED | `blocks=len/512`、`dev/ino=0`、`nlink=1` 占位值错误；改 AllocationSize/FileId/压缩稀疏语义 |
| R9-004 | 双平台 | CONFIRMED | 无原生批量枚举、单线程、多遍遍历（`/` 101.2 s，HOME dev 60.7 s）；R9.1/R9.2 重构 |
| R9-005 | macOS | REPRODUCED | Cargo 1.98 split build-dir 项目无候选（`.cargo-build-lock` 未识别）；修 lock 探测并回归 1.90/1.94/1.95/1.98 |
| R9-006 | macOS | CONFIRMED | 开发扫描多遍+1,175 子进程+每资产全量树快照；统一 Inventory + 批量/缓存 cargo + 流式验证 |
| R9-007 | macOS | CONFIRMED | 全盘协调器 5 阶段串行 + 300ms 轮询、跨模块不共享；单次扫描协调器 + 索引派生 |
| R9-008 | macOS | CONFIRMED | 首批结果需 discovery 完成（9.33 s）；发现阶段流式输出 |
| R9-009 | macOS | CONFIRMED | dev 整盘只扫 `/Users` 且噪声剪枝，UI 称“整个 Mac”；统一范围分层并披露 |
| R9-010 | macOS | CONFIRMED | APFS clone 释放高估（报 64MiB 实 0）；clone id 检测 + purge 预检 + 置信度 |
| R9-011 | macOS | CONFIRMED | build 指标按目录名命中 vs cleanable 证据口径；改用规则/证据分类指标 |
| R9-012 | macOS | CONFIRMED | 无持久索引/FSEvents/USN/真实增量；R9.2 实施 |
| R9-013 | macOS | CONFIRMED | 硬链接跨模块/跨项目去重不一致、cleanable=false 仍有 reclaimable；统一索引去重/字段语义 |
| R9-014 | Windows | CONFIRMED | 保护清单纯 Unix 路径；补 Windows 保护与能力协商 |
| R9-015 | 双平台 | CONFIRMED | 大量类别无规则（Java/Android/容器/AI/国内软件/Windows 开发栈等）；R9.4 规则引擎与补齐 |
| R9-016 | macOS | CONFIRMED | dupes 硬链接文件内容副本漏报；每 inode 取代表参与分组 |
| R9-017 | macOS | CONFIRMED | dupes 无缓存/串行/clone 估算高估；并行+缓存+clone 共享语义 |
| R9-018 | macOS | CONFIRMED | 不执行官方卸载器、不做卸载前后差分、残留仅按未安装 bundle id；补归属/官方卸载/状态细分 |
| R9-019 | Windows | CONFIRMED | 无 Windows 应用发现/卸载/残留/启动项；R9.6 实现 |
| R9-020 | macOS | CONFIRMED | Python walk / 资产树快照性能与 Swift `.build` cleanable=0；流式验证+定位修复 |
| R9-021 | macOS | CONFIRMED | 智能规则覆盖窄（13 条）；按规则引擎扩展 |
| R9-022 | macOS | CONFIRMED | Git 跟踪 node_modules 可手动清理；增加 tracked/手工修改检测 |
| R9-023 | macOS | CONFIRMED | 整盘扫 `/System` 等 42.8+39 GiB 非清理目标、356 MB 内存、无可信 unknown 指标；分层+流式索引 |
| R9-024 | macOS | CONFIRMED | purge 释放语义（clone）；加 observed delta/confidence |
| R9-025 | macOS | CONFIRMED | 字段口径混叠（protected_bytes/reclaimable/size_bytes）；统一 Accounting 结构 |
| R9-026 | macOS | CONFIRMED | 整份 JSON IPC/持久化、轮询；摘要/分页 + 索引查询 |
| R9-027 | 双平台 | SUSPECTED | 测试门禁依赖环境（16 环境失败）与缺 Windows cleanup CI；固定夹具/归因 |

（完整 31 条见 `25-issue-register.md`。）

---

## 7. 目标架构与实施路线（摘要）

```text
Desktop(React/Tauri)
  → Cleanup Application Service
  → Cleanup Core (Rust):
      Scan Coordinator → Platform Enumerator → File Inventory → SQLite Persistent Index
      → Incremental Refresh (FSEvents/USN + 回退全量) → Disk Accounting(confidence)
      → Rule Engine(声明式+schema + 原生 Rust validator) → Developer/App/Duplicates
      → Protection Policy → Planning → Execution → Quarantine/Recovery/History
  → Platform Abstraction:
      macOS: getattrlistbulk, FSEvents, APFS accounting, bundles/receipts/codesign, Trash
      Windows: FileIdBothDirectoryInfo/FindFirstFileEx, USN, NTFS accounting, Registry/MSI/AppX/Services, Recycle Bin
```

- 复用：保护策略、Unix 安全执行链、计划/隔离/恢复状态机、Cargo 证据链、现有业务记录表。
- 重构：扫描/快照→Inventory+索引；large/dupes/disk/smart 共享索引；规则→声明式+schema；应用归属/卸载模型。
- 新建：平台枚举层、SQLite 索引与迁移、增量 cursor、Windows 执行/应用/保护、规则引擎。
- 不做：微服务、常驻数据库服务、内核驱动、插件运行时、未审计远程规则/清理引擎依赖。

路线：**R9.1** 平台枚举+并行+统一会计+修 1.98 build-dir+流式首批结果 → **R9.2** SQLite 索引（先 benchmark 写入/容量）+ FSEvents/USN+20 场景增量 → **R9.3** clone/共享/真实释放置信度 → **R9.4** 规则引擎+覆盖补齐（Node/Python/Go/Java/Android/Apple/容器/AI/国内软件/Windows 开发）→ **R9.5** Windows 执行安全链+tracked 保护+故障/竞态夹具 → **R9.6** 双平台卸载/归属/官方卸载器 → **R9.7** 重复引擎修复（硬链接/clone/缓存/并行）→ **R9 Final** 双平台真机验收+真实 Desktop+全部门禁。每阶段目标/非目标/影响文件/迁移/风险/测试/性能与安全门禁/完成条件/依赖见 `26-implementation-roadmap.md`。

---

## 8. 门禁与最终状态

本轮 30 项审计门禁：**24 PASS / 3 PARTIAL / 1 NOT_EXECUTED(BLOCKED) / 其余见 30 号文档**：
- PARTIAL：`PERSISTENT_INDEX_FEASIBILITY`（SQLite 1M/5M 写入/容量 benchmark 未执行）、`INCREMENTAL_SCAN_FEASIBILITY`（无 FSEvents/USN 运行 PoC，20 场景未全部实测）、`INDEPENDENT_REVIEW`（同会话自查，无第三方独立审计员）。
- BLOCKED/NOT_EXECUTED：`WINDOWS_NATIVE_BENCHMARK`（无 Windows 真机/VM/runner；`WINDOWS_NATIVE_RUNTIME = BLOCKED`；已交付可交叉编译的 Windows PoC + `windows/acceptance.ps1` 验收包，不得把交叉编译/Mock 当通过）。

分层结论：
| 维度 | 状态 |
|---|---|
| Audit Completion | PARTIAL（覆盖完整；上述 3 项与 Windows 运行时未执行/受限已明示） |
| Current Product Quality | FAIL |
| Architecture Readiness | PARTIAL |
| Implementation Readiness | PARTIAL |
| macOS Runtime Validation | PASS（只读真实数据 + 隔离清理/恢复/释放实验） |
| Windows Runtime Validation | BLOCKED |

**审计完成 ≠ 产品达标**；修复必须以 27 号验收契约逐项证明（真实验证 property：符号链接目标不被删除、硬链接最后引用释放、split build-dir 重建、clone 释放对账、Windows 真机等）。

---

## 9. 可复验资产与证据

- 脚本/PoC（仓库内）：`scripts/cleanup-engine-audit/`：
  - `bench-muxlayer/`（只读 harness：dev-scan/disk-scan/smart-scan/apps/dupes-scan/large-scan/accounting/quarantine-probe/marker-census）
  - `macos-native-scanner/`（std vs getattrlistbulk × serial/parallel；与 accounting 对账一致）
  - `windows-native-scanner/`（FileIdBothDirectoryInfo + USN；交叉编译通过；仅接口/骨架，未真机）
  - `make_fixtures.py`、`make_false_positive_fixtures.py`、`run_real_benchmarks.sh`、`windows/acceptance.ps1`、`README.md`
- 原始结果（本地不提交）：`/private/tmp/muxlayer-r9-results/`。
- 完整分册（仓库内）：`docs/cleanup-center/r9-master-audit/00–30`。
- 本轮资源清理：仅在 `/private/tmp/muxlayer-r9-fixtures`、`/private/tmp/muxlayer-r9-external`、`/private/tmp/muxlayer-r9-results` 产生临时数据；仓库新增仅文档与 `scripts/cleanup-engine-audit/`；未提交/push/tag；未改生产代码与用户配置。

## 10. 未验证与限制（请评审时保留）

- 无 Windows 真机/VM；Windows 仅编译检查/源码审计/API 调研/PoC 交叉编译。
- 商业产品官网抓取失败；2DriveScan 无 commit SHA（main tarball）。
- 真实 HOME/整盘为近似热缓存（未清缓存/未重启）；非原子快照存在 0.18% 级并发差异。
- 无真实 Desktop 帧级/IPC 性能采样；前端 1138 单测本轮未重跑（未改前端）。
- SQLite 索引容量/写入、FSEvents/USN 运行、真实隔离执行（清空/卸载）等待 R9 实施阶段验证。
- 历史 361.81/97.23 GiB 快照数据已不在本机，历史解释引用 R2.1 文档证据，当前对账用当前快照重新计算。
