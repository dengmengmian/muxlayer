# 03 外部项目对比（源码级）

审计方式：在 `/private/tmp/muxlayer-r9-external/` 浅克隆固定 Commit 的源码并逐文件阅读；2DriveScan 通过 codeload tarball 获取 `main`。商业产品官网在本轮网络环境无法抓取（TLS/网络失败），只列公开可确认的产品定位，不推测其内部算法，不作为架构论据。逐项“性能”区分社区/文档声明与本轮实测。

## 1. dua-cli

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/Byron/dua-cli · `7d6341390da970f56225d659dbfbe1be66598f10`（2026-12-14） |
| 许可证 | MIT |
| 技术栈 | Rust（2024 edition）、crossbeam channel、`dua-lib`、Windows `windows-sys`、macOS `getattrlistbulk` |
| 核心文件 | `crates/dua-lib/src/lib.rs`（Walk/MultiWalk worker pool）、`src/macos/mod.rs` + `macos/attributes.rs`（bulk 读取与解析）、`src/windows.rs`（`GetFileInformationByHandleEx`）、`src/traverse.rs`（聚合树）、`src/inodefilter.rs` |
| 核心算法 | 固定 worker 池 + bounded channel 批量投递目录；每个目录由 `NativeReadDir` 一次枚举；macOS 用 `getattrlistbulk(2)` 读取 name/objtype/dev/fileid/modtime/flags + file linkcount/allocsize/datalength，可选 `ATTR_CMNEXT_CLONEID/EXT_FLAGS` 与 `FSOPT_PACK_INVAL_ATTRS`；返回记录按 8 字节对齐。Windows 用 `CreateFileW(FILE_FLAG_OPEN_REPARSE_POINT)` + `GetFileInformationByHandleEx(FileIdBothDirectoryInfo/FileFullDirectoryInfo/FileStandardInfo)`。硬链接以 inode 过滤，APFS clone 通过 clone id + `EF_MAY_SHARE_BLOCKS` 去重（opt-in）。 |
| 数据结构 | Arena 化 `Tree` + `TreeIndex(NonZeroU32)`，`EntryData` 内联 size/mtime/entry_count/flags；worker 本地 batch。 |
| 平台 | macOS（bulk 原生）、Windows（`windows-sys` 原生）、其他 Unix 用 filesize crate。 |
| 优点 | 1) bulk 枚举 + 对齐缓冲 + 回退链（EACCES 降级 list-only、ENOTSUP 回退 readdir）；2) Windows 枚举同时拿 FileId 和 AllocationSize；3) 显式 APFS clone 去重选项并标注 opt-in；4) `Walk::restart` 复用 worker 线程。 |
| 缺陷 / 限制 | clone 去重需显式开启（默认不精确）；Tree 内存随条目数线性增长；Windows 源码处理 reparse 较保守但无 USN/MFT 增量。 |
| 性能 | README 仅声明并行扫满 SSD、无固定吞吐承诺；本轮未直接编译运行 dua（避免引入新依赖）。 |
| 可借鉴 | bulk 属性解析与降级策略；Windows `FileIdBothDirectoryInfo`；clone_id 检测；arena 数据结构与有界 batch。 |
| 不建议照搬 | 直接依赖整个 `dua-lib`（与 Tauri/UI 耦合、许可证与维护面需评估）；内存全树模型对百万级/多模块复用需改为分页/索引。 |
| MuxLayer 对照 | MuxLayer 无原生枚举、单线程磁盘扫描、无 clone 检测、无 Windows 实现。 |

## 2. 2DriveScan

| 项 | 内容 |
|---|---|
| 来源 / 版本 | https://github.com/joostiphone/2drivescan · `main` tarball（2026-12-31 下载；CHANGELOG 0.6.0, 2026-12-11；GitHub API 不可达未固定 SHA） |
| 许可证 | MIT |
| 技术栈 | Rust + rayon + Tauri；`crates/scan-core` |
| 核心文件 | `crates/scan-core/src/listing.rs`（`getattrlistbulk` + 回退、`setiopolicy_np` 禁止云文件实体化）、`src/scanner.rs`（rayon 并行 + 结果树）、`src/tree.rs`（arena 节点 + Hidden 合成节点）、`src/store.rs`（LZ4 压缩扫描文件）、`src/duplicates.rs`（XXH3-128 三阶段） |
| 核心算法 | 每个目录 rayon 任务内 `list_dir_bulk`（256 KiB 线程本地缓冲，抽 ATTR_CMN_RETURNED_ATTRS/NAME/DEVID/OBJTYPE/MODTIME/FILEID + FILE_LINKCOUNT/ALLOCSIZE；ENOTSUP 回退 read_dir）；16 个分片 `Mutex<HashSet<(dev,ino)>>` 硬链接去重；后续扫描按“目录 mtime 未变则复用旧子树”增量，但会对 ≥16 MiB 文件重新测量（其余文件大小变化不会触发目录 mtime，属于已知近似）；重复文件先按首/尾 16 KiB XXH3 再全量 XXH3-128；扫描结果可保存/恢复（自定义二进制 + LZ4）。 |
| 数据结构 | `DirTmp`/`FileTmp` 临时树 → 扁平 `Tree` arena；`Kind::Hidden` 表示已用但未归属空间。 |
| 平台 | macOS（bulk）；其他平台 `listing.rs` 有回退路径（Windows 未在本轮源码审计范围内验证）。 |
| 优点 | 1) 明确 `setiopolicy_np` 禁止 dataless 文件触发下载；2) 目录 mtime 增量 + 中断续扫；3) 解析器有 `bulk_listing_matches_read_dir` 单元测试；4) “未归属空间”合成节点显式呈现。 |
| 缺陷 / 限制 | 1) 目录 mtime 增量对“未变目录内文件内容/大小变化”不可靠，只补测 ≥16 MiB 文件，且无变更日志/事件 id，属于启发式；2) 无 APFS clone 去重；3) 重复文件哈希为 XXH3 非密码学，用于分组可，但仍需人工确认；4) 单卷边界依赖 dev id，网络/云卷语义需额外测试。 |
| 性能 | README 声明“数十万文件/秒（macOS getattrlistbulk）”。本轮独立 PoC（同类实现）在真实开发目录 630,637 文件 / 90.8 GiB 分配空间上测得 bulk-parallel 3.9 s（约 16 万文件/s，热缓存），40k 小文件夹具 24 ms（约 166 万文件/s）；声明在热缓存下可信，但真实机器上受目录数/IO 影响显著，不能用单一数字承诺。 |
| 可借鉴 | `getattrlistbulk` 解析 + 回退、禁止云文件实体化、目录 mtime 增量的**限制说明**、未归属空间呈现、扫描文件压缩存储。 |
| 不建议照搬 | 目录 mtime 作为唯一增量依据；无 clone 去重；自定义二进制格式（MuxLayer 优先 SQLite 可查询/迁移）。 |
| MuxLayer 对照 | MuxLayer 300 万文件整盘扫描 101 s（约 3.5 万文件/s），无 bulk/并行/增量事件，snapshot 不压缩存 SQLite 仅展示字段。 |

## 3. Mole

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/tw93/Mole · `ab35465be79fcd22e938b1552aa8f8d943d9dae5`（2026-12-31） |
| 许可证 | GPL-3.0（只做行为/风险研究，不复制代码） |
| 技术栈 | Go（分析器/CLI）+ bash 清理模块；`appfiles.json` 规则数据；72 个 `*_test.go` |
| 核心文件 | `cmd/analyze/read_dir_darwin.go`（`getattrlistbulk` + `ATTR_CMNEXT_CLONEID`）、`cmd/analyze/clone_darwin.go`、`cmd/analyze/scanner.go`（并发、`mdfind` 辅助、`du` 兜底、超时/取消 publication）、`lib/clean/project.sh`（purge 保护、Git/进程/手工修改检测、node_modules 锁文件标记）、`lib/clean/caches.sh`（缓存/Service Worker 保护）、`lib/uninstall/*.sh`、`appfiles.json` |
| 核心算法 | 并行目录扫描；bulk 返回 clone id + `EF_SHARES_ALL_BLOCKS`（`0x40`）并按 `(dev, cloneID)` 去重；项目清理是“名称候选 + 强证据过滤”：需 marker（如 lockfile/packageManager）、检测手工修改/新增文件（mtime 对比安装记录）、进程占用、活跃项目、git 状态保护；卸载基于应用相关路径与 `mdfind` 补充。 |
| 数据结构 | Go `scanDirEntry` 兼容 `fs.DirEntry`；项目 purging 以临时清单/流式文件记录。 |
| 平台 | 主分支 Go 文件带 `//go:build darwin`，清理脚本是 macOS 路径；README 指向独立 `windows`/`linux` 分支；`appfiles.json` 有 `windows` 段（至少记录自身 CLI 路径），但主分支无 Windows 清理实现。本轮克隆 windows 分支网络失败，未审计其内容，Windows 成熟度**未验证**。 |
| 优点 | 1) clone 识别；2) 对 `node_modules` 等做手工修改/锁文件/活动进程保护；3) 测试数量多且覆盖安全边界；4) 脚本中明确标注 `# SAFE` 审计注释。 |
| 缺陷 / 限制 | 1) 大量 bash + 外部命令（`find`/`du`/`mdfind`）带来解析/编码/平台差异风险；2) 名称启发式仍需复杂补丁式保护；3) Windows 非主分支路径，成熟度未知。 |
| 性能 | 未独立运行（GPL 脚本未执行，符合本轮禁止运行未审计第三方清理脚本）。 |
| 可借鉴 | 活跃进程/项目保护、手工修改检测、clone id + shares-all-blocks 判定、老缓存清理需受限目录。 |
| 不建议照搬 | GPL 代码/脚本；基于名称的宽泛规则；依赖外部命令的清理路径。 |
| MuxLayer 对照 | MuxLayer 的 Rust 证据链更严格，但规则覆盖远少于 Mole（Mole 有大量应用/系统清理定义，MuxLayer 仅 13 条智能规则）；MuxLayer 无 clone 检测、无活跃进程守卫之外的“手工修改/新文件”守卫（仅 Rust 有快照证据）。 |

## 4. Czkawka

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/qarmin/czkawka · `08fe47e9b16aaad5f4c77125a4b926f10688830c`（2026-12-30） |
| 许可证 | MIT（图标 CC BY 4.0） |
| 技术栈 | Rust、rayon、`xxhash-rust`、`bincode`、`blake3` |
| 核心文件 | `czkawka_core/src/tools/duplicate/{mod.rs,core.rs,tests.rs}`、`src/common/cache.rs`、`src/common/deletion.rs`、`src/tools/disk_usage`（其它工具） |
| 核心算法 | 重复文件：按大小/名称/大小+名称分组 → hardlink 通过 dev/ino `IndexSet` 排除 → prehash（默认读首尾受限长度，`hash_calculation_limit`，缓冲 2 MiB）→ 按完整 hash（BLAKE3/XXH3 可选）分组 → 可持久化 prehash/full-hash 缓存；缓存条目以 `size + modified_date` 校验，命中后直接复用；删除支持普通删除/Trash/硬链接替换，逐项返回错误。 |
| 数据结构 | `BTreeMap<u64, Vec<DuplicateEntry>>` 分组；缓存 BTreeMap 序列化；`CommonToolData` 统一 stop_flag/进度/消息。 |
| 平台 | 跨平台（Linux/Windows/macOS 桌面 + CLI）；Windows 路径用 `file_id`，Unix 用 `dev+ino`。 |
| 优点 | 1) prehash 缓存显著减少大文件重复读；2) 失效维度为 size+mtime（比只 mtime 好，但仍会漏掉同 size/mtime 的内容变化）；3) 硬链接替换为显式删除方法，节省空间且保留链接；4) 进度/停止/错误消息体系完整。 |
| 缺陷 / 限制 | 1) 缓存不校验内容，size+mtime 相同即复用（对手动改 mtime/同尺寸覆盖有陈旧风险）；2) 默认 prehash 只读首尾，需要 full hash 才能确认；3) 删除不进入系统级隔离区（可选择 Trash，但无自有恢复/事务模型）。 |
| 性能 | 未独立运行；代码显示全量阶段并行 + 2 MiB 线程缓冲。 |
| 可借鉴 | prehash→full hash 两级过滤、硬链接 inode 去重、硬链接替换、缓存表键设计（建议加 ctime/inode/generation 防误用）、取消令牌。 |
| 不建议照搬 | 仅 size+mtime 缓存失效；直接删除模型；过大的工具集合。 |
| MuxLayer 对照 | MuxLayer 已有大小→采样→SHA-256→逐字节确认四阶段（更严格），但**没有持久化哈希缓存**、无硬链接替换、无 clone 处理；默认仅 4 MiB 以上。 |

## 5. Pearcleaner

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/alienator88/Pearcleaner · `7724df7111bff82ae243301cf701992ef05ecf19`（2026-06-22） |
| 许可证 | Apache-2.0 + Commons Clause（禁止售卖衍生功能，不适用于商业产品复制） |
| 技术栈 | Swift / AppKit，macOS 原生 |
| 核心文件 | `Pearcleaner/Logic/AppPathsFetch.swift`、`Locations.swift`、`Logic/Logic.swift`、`Logic/FileSearch/*` |
| 核心算法 | 应用身份来自 bundle id、名称、版本去数字后缀、entitlements、team id、company（3 段 bundle id 第 2 段）、通用后缀剥离（helper/agent/daemon/...）；在大量固定路径（`~`、`~/Library/*`、`/Library/*`、`/private/tmp`、`/usr/local/*`、`~/Documents`、`~/Desktop`、Steam 目录等）按名称/前缀/包含关系匹配，支持 strict/enhanced/deep 三档灵敏度；Spotlight (`mdfind`) 补充搜索；容器通过 `containerURL` + `Containers` 目录按 bundle id 匹配；删除走系统 Trash/Authorization Services + Undo。 |
| 数据结构 | `collectionSet: Set<URL>` 去重；`cachedIdentifiers` 预格式化匹配串。 |
| 平台 | 仅 macOS。 |
| 优点 | 1) 关联维度覆盖广（entitlements/team id/containers/vendor 目录）；2) strict 默认；3) Trash + undo；4) 有 `ZombieFileStorage` 记忆关联文件。 |
| 缺陷 / 限制 | 1) 名称/前缀/包含匹配 + 用户可调 deep 模式天然有误删风险（README/Issue 社区常见问题；本轮无法拉取 GitHub issues 复核具体案例，标为 **需要 issue 级复核的已知风险**）；2) 扫描范围包含 `~/Documents`/`~/Desktop`/`/private/tmp`/`/usr/local`，仅凭名称相似可能命中其他厂商/用户文件；3) Commons Clause 不可复制。 |
| 性能 | 未运行（Swift 应用 + 未编译）。 |
| 可借鉴 | 归属维度清单与 strict/增强/深度分级（MuxLayer 已采用 L1/L2/L3 + shared/protected，更保守）；容器/entitlement/team id 证据；Undo 思路（MuxLayer 已有隔离区）。 |
| 不建议照搬 | 名称包含/模糊匹配进入默认选中；扫用户文档目录；Commons Clause 代码。 |
| MuxLayer 对照 | MuxLayer 关联证据分级更保守，但覆盖目录少（不搜 Documents/Desktop/usr/local/private/tmp；无 Spotlight 补充；不调用官方卸载器），且应用卸载只移动到隔离区，不执行 vendor 卸载流程。 |

## 6. WinDirStat

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/windirstat/windirstat · `e7ab3ba7a3e8285abf054610e02113606b4bf5f0`（2026-12-27） |
| 许可证 | GPL-3.0-or-later |
| 技术栈 | C++/Win32，MFC 风格 UI |
| 核心文件 | `windirstat/FinderBasic.cpp`（`NtQueryDirectoryFile`）、`FinderNtfs.cpp`（直接读 `$MFT::$DATA`）、`FinderWsl.cpp`（WSL 9P）、`Item.cpp`（reparse/symlink/junction/cloud 处理）、`FinderMtp.cpp` |
| 核心算法 | 普通卷：`NtQueryDirectoryFile(FileIdFullDirectoryInformation)` 批量 128 KiB（远程 64 KiB）一次取 name/attributes/AllocationSize/EndOfFile/FileId；不支持 FileId 时降级 `FileFullDirectoryInformation`；AllocationSize 为 0 且文件非空/压缩/稀疏时用 `GetCompressedFileSize` 补查；逻辑大小缺失时 `GetFileSizeEx`；reparse tag 识别（MOUNT_POINT/JUNCTION/SYMLINK/CLOUD/WOF），junction 通过 `FSCTL_GET_REPARSE_POINT` 区分；NTFS 整卷可选直接读 MFT（解析 USA fixup、data runs、合并 extension records），失败回退目录枚举；WSL/远程/MTP 独立 Finder。 |
| 数据结构 | `CItem` 树；`FinderNtfsContext` 分页 record（256/页）+ parent→children map + name arena。 |
| 平台 | Windows 原生（含 WSL/MTP/UNC 特殊路径）。 |
| 优点 | 1) 批量目录枚举而非逐文件 API；2) 处理 WOF/压缩/稀疏/云占位符；3) MFT 直读 + 回退；4) 明确处理远程重定向器与 64 KiB 限制。 |
| 缺陷 / 限制 | 1) MFT 直读需管理员且强 NTFS 依赖；2) 大量 Win32 特殊路径代码，难跨平台复用；3) `NtQueryDirectoryFile` 非常规 Win32 文档 API（未公开契约，需运行时回退）。 |
| 性能 | 未在 Windows 运行（无环境）。 |
| 可借鉴 | FileIdFull/BothDirectoryInformation 批量枚举、reparse/cloud/WOF 处理、压缩/稀疏补查、MFT 仅作增强模式并保留目录枚举兼容路径、UNC 缓冲区降级。 |
| 不建议照搬 | GPL 代码；NtQueryDirectoryFile 作为唯一路径；整卷 MFT 作为默认（权限/ReFS/exFAT 限制）。 |
| MuxLayer 对照 | MuxLayer 无 Windows 实现；需从零建标准模式（`FindFirstFileExW`/`GetFileInformationByHandleEx`）与增强模式（USN/MFT）。 |

## 7. Bulk Crap Uninstaller (BCU)

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/Klocman/Bulk-Crap-Uninstaller · `30da609384c98ba6e35c6530129541ea4ff3970a`（2026-09-08） |
| 许可证 | Apache-2.0 |
| 技术栈 | C# / .NET / WinForms |
| 核心文件 | `source/UninstallTools/Factory/{RegistryFactory,ApplicationUninstallerFactory,StoreAppFactory,ChocolateyFactory,ScoopFactory,SteamFactory,WindowsFeatureFactory,PresetFactory,DirectoryFactory}.cs`、`Uninstaller/UninstallManager.cs`、`Junk/{JunkManager,ProgramFilesOrphans}.cs`、`UninstallTools/ApplicationUninstallerEntry.cs` |
| 核心算法 | 多工厂合并：注册表 `HKLM/HKCU` 的 `Uninstall` 与 `Wow6432Node`、MSI products、Store/AppX、Steam/Choco/Scoop、目录扫描、Preset；每个条目保留 UninstallString/QuietUninstallString/InstallLocation/EstimatedSize/SystemComponent 等；卸载优先 Quiet 再普通，识别 MsiExec 并生成 `MsiExec /X`，可模拟；残留使用多 `IJunkCreator` + 置信度打分（ProgramFiles 孤儿看是否含 exe、是否仍被其他应用名/发行商/安装位置引用、深度衰减、文件数量、是否空目录等）；支持卸载前后对比与缓存。 |
| 数据结构 | `ApplicationUninstallerEntry` 汇总模型；`ConfidenceRecord` 集合；多线程 `ThreadedWorkSpreader`。 |
| 平台 | Windows 全系（Win32/MSI/MSIX/Store/WinGet 生态等）；无 macOS。 |
| 优点 | 1) 软件来源覆盖完整；2) MSI/Quiet 卸载路径处理；3) 残留置信度显式化、考虑“仍被其他应用使用”；4) 支持验证/模拟与 Windows Feature/Update。 |
| 缺陷 / 限制 | 1) 仍依赖名称/路径相似度与启发式，存在误判可能（因此用置信度而非自动删）；2) 多工厂合并需去重与冲突处理；3) C#/WinForms 技术栈与 MuxLayer 不共享。 |
| 性能 | 未运行（无 Windows）。 |
| 可借鉴 | 应用来源模型（Registry 32/64、MSI、MSIX、Store、便携/目录）、卸载前记录快照 + 卸载后差异、MsiExec 专用参数、残留置信度与“其他应用仍引用”检查。 |
| 不建议照搬 | 直接复制启发式到默认删除；任意执行未验证 UninstallString 的宽松处理（MuxLayer 必须限制参数、路径白名单、用户确认与官方卸载优先）。 |
| MuxLayer 对照 | MuxLayer 应用发现只有 macOS Bundle，无注册表/MSI/Store/便携应用/Windows Feature；无官方卸载器执行；残留只按未安装 bundle id 判。 |

## 8. BleachBit

| 项 | 内容 |
|---|---|
| 来源 / Commit | https://github.com/bleachbit/bleachbit · `21b08f1db3732d4cb96959bf0a4be96bdfd9aa27`（2026-12-29） |
| 许可证 | GPL-3.0；109 个 cleaner XML 文件头标注 GPL-3.0-or-later |
| 技术栈 | Python + Gtk + XML 声明式 cleaners |
| 核心文件 | `cleaners/*.xml`（109 个）、`bleachbit/Action.py`（delete/winreg/cookie/json/ini 等 action）、`bleachbit/Command.py`、`bleachbit/Worker.py`、`bleachbit/CLI.py`、`bleachbit/ProtectedPath.py`、`bleachbit/special/` 模块、`share/protected_path.xml` |
| 核心算法 | Cleaner XML 声明：`<var>` 展开 `$$var$$`、`<option>` 带 label/description/warning、`<action command="delete|shred|winreg|cookie|json|ini|process" search="file|glob|walk.all|deep" path=... os=...>`；preview 与 clean 由同一套 `get_commands()` 生成 `Command` 对象（dry-run 只统计大小/展示），真正执行时再调用；`ProtectedPath` 读取 XML 定义的受保护路径并警告；cookie 清理保留 keep-list；CLI `--preset`/`--all-but-warning`/`--except`。 |
| 数据结构 | XML → Cleaner/Operation/Action → Command 生成器；按 `os` 属性做平台过滤。 |
| 平台 | Linux/Windows/macOS（各自 cleaner 有 os 属性；如 Chrome 分 windows/macos/linux/unix 路径）。 |
| 优点 | 1) 声明式规则新增无需改核心；2) preview 与执行同源避免“预览和删除不一致”；3) 平台/os 条件、变量、glob 明确；4) 警告与保留清单机制。 |
| 缺陷 / 限制 | 1) GPL 规则不可复制进闭源产品；2) 依赖路径拼接与 glob，复杂应用语义（共享数据、版本迁移）仍需 special 代码；3) 无隔离区/恢复（delete/shred 语义）；4) XML 规则质量参差需逐条测试与审查。 |
| 性能 | 未运行。 |
| 可借鉴 | 声明式规则 schema 思路（path/var/os/search/warning/default）、preview 与执行同源、保护路径独立清单、规则按平台过滤、cookie/JSON/INI 等结构化清理单独 action。 |
| 不建议照搬 | GPL cleaner XML；直接 delete/shred 无恢复；`walk.all` 无上限递归删除。 |
| MuxLayer 对照 | MuxLayer 规则硬编码在 Rust 中，无规则版本/停用/回滚/平台过滤表，扩展新规则需改核心；已有隔离区与更严保护。 |

## 9. 商业产品（官方资料受限，不作算法推断）

本轮尝试抓取官方站点元数据全部超时/无响应（网络/TLS 限制），无法在本报告中对官方文档逐条取证。以下仅记录公开定位，**不作为架构设计依据，也不声称其内部算法**：

| 产品 | 公开定位（未在本轮网络复验） |
|---|---|
| CleanMyMac | macOS 综合清理/优化套件，含缓存、卸载器、空间分析 |
| DaisyDisk | macOS 磁盘空间可视化与扫描 |
| AppCleaner | macOS 应用卸载及关联文件查找 |
| WizTree | Windows 磁盘空间分析（官方长期宣传直接读取 NTFS MFT） |
| TreeSize | Windows 磁盘/存储分析（文件系统枚举、报表） |
| Revo Uninstaller | Windows 卸载与残留扫描 |
| Geek Uninstaller | Windows 轻量卸载工具 |

后续若需要把商业产品作为证据，必须在可访问官方文档的环境补齐“页面 URL + 抓取日期 + 原文摘录”，再写入对比表。

## 10. 横向结论

| 能力 | 行业成熟做法 | MuxLayer 现状 | 差距 |
|---|---|---|---|
| macOS 枚举 | `getattrlistbulk` + 有界并行 + 回退（dua/2DriveScan/Mole） | `walkdir` + 每文件 lstat，单线程 | 4–5× 吞吐差距；无回退/云文件策略 |
| Windows 枚举 | `GetFileInformationByHandleEx`/`FindNextFileEx` 批量 + FileId + AllocationSize（dua/WinDirStat） | 无法编译；stub；错误分配口径 | 需从零实现 |
| 空间精确性 | hardlink inode/FileId 去重 + clone id + 压缩/稀疏补查 | hardlink 去重（单扫描内），无 clone/压缩/稀疏拆分 | 估算偏差，需明确披露 |
| 增量 | 目录 mtime 启发式（2DriveScan）、哈希缓存（Czkawka）、变更日志（成熟商业） | 仅内存快照 mtime + 已记录文件 lstat | 无事件日志、无持久索引、无跨重启 |
| 重复文件 | 大小→prehash→full hash→缓存/硬链接替换 | 大小→采样→SHA-256→逐字节，无缓存 | 缺缓存与 clone/hardlink 空间模型 |
| 规则 | 声明式 + 平台字段 + 预览同源（BleachBit） | 硬编码 Rust 规则，13 条智能规则 | 需规则引擎与覆盖补齐 |
| 卸载 | 多来源应用清单 + 官方卸载器 + 归属证据/置信度（BCU/Pearcleaner） | 仅 macOS Bundle 发现 + 隔离删除，不执行官方卸载器 | 覆盖与归属模型不足，Windows 缺失 |
