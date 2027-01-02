# 04 · WinDirStat 源码研究报告（Batch A Final v2）

## 元信息与验证边界

| 项 | 内容 |
| --- | --- |
| 项目 | WinDirStat（Windows 磁盘分析与清理辅助工具） |
| 仓库 | https://github.com/windirstat/windirstat |
| 固定提交 | `ed4d96b6788a48e8fc9f2fe252323cda91672ba7`（2027-01-01） |
| 许可证 | GPL-3.0-or-later（`LICENSE.md`，源码文件头 SPDX `GPL-3.0-or-later`） |
| 本地只读副本 | `/private/tmp/muxlayer-r9-a3-src/windirstat/` |
| 读取范围 | `windirstat/` 源码、`tests/Scenarios/` 场景测试、`README.md`、`LICENSE.md` |
| MuxLayer 对照基线 | 分支 `cleanup-engine-r9`，commit `6a27ffe`（工作区存在其他未提交改动；本报告按读取时的 `crates/muxlayer-cleanup/src/` 源码行号引用） |
| 验证方式 | 只读源码静态核对与行号复核；**未编译、未执行 WinDirStat 或其测试，也未运行 MuxLayer 测试**。表中引用自有测试仅表示仓库存在该覆盖，不代表本轮运行通过 |

> 说明：本报告只回答机制、边界与 MuxLayer 可借鉴/应拒绝的部分，不复制 WinDirStat 代码，也不建议引入其 GPL 代码或依赖。
>
> 路径约定：WinDirStat 源码/测试路径均相对其仓库根（如 `windirstat/FinderBasic.cpp`、`tests/Scenarios/Filesystem.ps1`）；“空间语义小结”表内 `FinderBasic.cpp`/`FinderNtfs.cpp`/`Item.cpp`/`Item.Extended.cpp`/`CsvLoader.cpp`/`WinDirStat.cpp`/`WinDirStatModel.cpp`/`WinDirStatModel.Actions.cpp`/`Options.h` 均位于 `windirstat/`。MuxLayer 短路径 `inventory/...`、`inventory.rs`、`windows.rs`（指 `inventory/windows.rs`）、`dupes.rs`、`candidates.rs`、`accounting.rs`、`large.rs`、`rules.rs`、`protection.rs`、`snapshot.rs`、`platform.rs` 默认指 `crates/muxlayer-cleanup/src/`，`fileplans.rs`、`smart_api.rs` 指 `src-tauri/src/cleanup/`，`tests/r7_...`/`tests/r9_...` 指 `crates/muxlayer-cleanup/tests/`。

## 结论摘要

1. **正常用户模式不依赖管理员**：WinDirStat 默认扫描路径是 `FinderBasic` 的目录枚举（`windirstat/FinderBasic.cpp:17-226`），使用 ntdll `NtQueryDirectoryFile` 批量取目录项、大小、属性与 FileId。只有“快速扫描（MFT）”才是管理员加速器；`UseFastScanEngine` 为真且目标是盘符时尝试 `FinderNtfsContext::LoadRoot`，失败立即清空上下文并回退 `FinderBasic`（`windirstat/Item.cpp:1404-1405, 1430-1434`）。
2. **MFT 加速条件严格**：必须能打开卷句柄、`FSCTL_GET_NTFS_VOLUME_DATA` 成功、能打开 `$MFT::$DATA`、取得 data runs、读出 MFT 根记录（记录 5）及其子表；任一失败 `LoadRoot` 返回 `false`（`windirstat/FinderNtfs.cpp:146-186, 517-525`）。UI 在未提权时标注“需要提升”，勾选快速扫描会提示 UAC 并重启提升（`windirstat/Dialogs/SelectDrivesDlg.cpp:814-822, 1048-1090`）。
3. **逻辑/物理空间分离**：标准模式用目录项的 `EndOfFile` 作逻辑大小、`AllocationSize` 作物理大小；当 `AllocationSize == 0` 且非云占位、非 UNC 时，用 `GetCompressedFileSize` 补查（`windirstat/FinderBasic.cpp:168-209`）。MFT 模式用 `Nonresident.FileSize` 与 `Compressed`/`AllocatedLength`，并识别 `WofCompressedData` 命名流（`windirstat/FinderNtfs.cpp:376-443`）。
4. **重解析点默认不跟随**：junction、目录 symlink、volume mount point 默认排除（`windirstat/Options.h:140-151`），`IsFollowingAllowed` 按 tag 决定（`windirstat/WinDirStat.cpp:142-151`），WOF 视为压缩，junction 单独归一（`windirstat/FinderBasic.cpp:137-163`）。
5. **硬链接按同卷 FileId 归组并只计一次**：`DoHardlinkAdjustment` 按 `GetIndex()`（FileId）遍历树，每组在 `<Hardlinks>` 下只计一份，父目录扣除各链接大小（`windirstat/Item.Extended.cpp:896-1014`）。但这是 UI 派生快照，且导出与 UI 对单文件物理大小口径不同（见发现 8）。
6. **Unknown 是卷级残差**：`UpdateSpaceItems` 计算 `total - free - tallied`，仅对盘符或管理共享根生效，并与 `<Free Space>` 一起在完成/刷新时重基线（`windirstat/Item.Extended.cpp:508-510, 634-691`；`windirstat/Item.cpp:1148-1186`）。它不是可审计分类，不能直接当“可清理”。
7. **刷新是“最外层分支重新枚举 + 祖先汇总重算”**：`RefreshItem` 直接调用 `StartScanningEngine`，`PruneNested` 只保留最外层选中项，逐项重新读目录/文件或一次列父目录，随后 `UpwardRecalcLastChange`、重建空间项与硬链接调整、`ReconcileScanResult`（`windirstat/WinDirStatModel.Actions.cpp:1058-1160, 1164-1320, 1488-1541`）。它没有字节级增量，MuxLayer 的增量快照规划更细，但应吸收其“祖先重算/派生快照失效/最外层去重”的不变量。
8. **对 MuxLayer 的总决策**：采用标准模式枚举回退、物理大小补查语义、重解析不跟随与按 tag 细分、硬链接代表+别名单次计费、最外层刷新去重、有界 Largest Files 与卷级残差隔离；拒绝要求管理员/直读 MFT 作为基础能力、拒绝 UAC 自动提权、拒绝把 UI 派生硬链接 0 值作为唯一真相。

## 对比总表（逐项发现）

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderBasic.cpp:12-15, 31-89, 290-292`; `windirstat/FinderBasic.h:34-65` | `FinderBasic::FindNext`, `FinderBasic::FindFile`, `FinderBasicContext` | 正常用户目录枚举：动态加载 ntdll `NtQueryDirectoryFile`；线程本地 128 KiB（远程 64 KiB）缓冲；先用 `FileIdFullDirectoryInformation(38)`，遇 `STATUS_INVALID_INFO_CLASS`/`STATUS_NOT_SUPPORTED`/`INVALID_PARAMETER` 降级 `FileFullDirectoryInformation(2)`；`NtOpenFile` 带 `FILE_OPEN_FOR_BACKUP_INTENT`，共享读/写/删 | 依赖非公开 ntdll API；降级后无 FileId，硬链接无法识别；能力按卷缓存；远程/9P 有额外缓冲与容量修正分支 | `inventory/windows.rs:328-450` 用公开 `GetFileInformationByHandleEx(FileIdExtdDirectoryInfo 19→FileIdBothDirectoryInfo 10)`；`inventory.rs:674-744` 打开失败回退 `read_dir+symlink_metadata`；`windows.rs:120-133` 长路径按需加 `\\?\` | 采用（保留公开 API 主路径与逐级回退；不引入 ntdll 私有依赖，按需补远程缓冲与卷能力缓存） | 源码静态核对 + MuxLayer 对照；未在 Windows 运行 |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderBasic.cpp:44-73, 303-306`; `windirstat/FinderBasic.h:23-28` | `FinderBasicContext::InitOnce`, `FinderBasic::GetIndex` | 每卷 `call_once` 判定 UNC/远程、9P 容量、`GetDiskFreeSpace` 簇大小、`SupportsFileId`；每条记录取 FileId，0 表示不可用 | 仅目录项可用时取得 FileId；网络卷可禁用；卷内唯一、跨卷需卷标识；簇大小缓存 | `inventory/windows.rs:223-253, 358-366` 用 `GetVolumeInformationByHandleW` 取卷序列号，失败用卷挂载路径 FNV 哈希；`windows.rs:163-181, 456-529` 解析 128/64 位 FileId；`inventory.rs:269` `identity_known` | 调整（采用按卷上下文与兜底；卷路径哈希仅弱身份，优先卷 serial/GUID 并显式标记） | 源码静态核对 |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderBasic.cpp:100-101, 168-219`; `windirstat/FinderBasic.h:100-101` | `FinderBasic::GetFileSizePhysical`, `FinderBasic::GetFileSizeLogical`, `FinderBasic::FindNext` | `AllocationSize` 为物理、`EndOfFile` 为逻辑；WOF tag 置 COMPRESSED；`AllocationSize == 0` 且非云占位、非 UNC 且（长度 > 簇或 sparse/compressed）时 `GetCompressedFileSize` 补查；`EndOfFile == 0` 且分配非 0 时打开文件查询长度 | 仅在分配为 0 时补查；离线云占位跳过；基本路径不解析 WOF 命名流；逐项补查有额外系统调用 | `inventory/windows.rs:257-313` 原生枚举取 EndOfFile/AllocationSize 与 sparse/cloud 标志，文件 `allocated_known=true`；`inventory.rs:360-439` 回退元数据在非 Unix 置 `allocated_known=false`；`platform.rs:57-60` 仍留有 `len/512` 旧兜底；无 `GetCompressedFileSize`/WOF 修正 | 采用补查策略（0/异常/压缩/WOF）；拒绝把 `len/512` 当物理空间 | 源码静态核对；WinDirStat `tests/Scenarios/Filesystem.ps1:153-184` 覆盖 sparse/compressed/WOF/hardlink/ADS（只读查看，未运行） |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderBasic.cpp:137-163`; `windirstat/Finder.h:66-80, 113-124`; `windirstat/Item.cpp:433-438`; `windirstat/WinDirStat.cpp:142-151`; `windirstat/Options.h:140-153` | `Finder::IsProtectedReparsePoint`, `Finder::RequiresBasicEnumeration`, `CDirStatApp::IsFollowingAllowed`, `CItem::AddDirectory` | 识别 reparse tag；WOF 视为 COMPRESSED；MOUNT_POINT 用 `FSCTL_GET_REPARSE_POINT` 区分 mount 与 junction；hidden+system+reparse 视为受保护；默认排除 junction/目录 symlink/volume mount point；reparse 目录强制 Basic 枚举 | 跟随是用户可开启选项，非硬不变量；默认对 cloud 等未知 tag 返回允许；follow 后可能跨出扫描根 | `inventory/windows.rs:259-300` 所有 reparse 一律记为 `EntryKind::Symlink` 且不跟随、不下钻；cloud/recall/offline 标 `dataless`；无 junction/mount/WOF 细分；`inventory.rs:485-493` 仅按 Symlink 计数 | 采用默认不跟随与受保护语义；调整按 tag 细分（WOF/cloud/junction/mount），避免把 WOF 文件当链接；拒绝默认跟随 | 源码静态核对；WinDirStat `tests/Scenarios/Filesystem.ps1:100-150` 覆盖 junction/symlink |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderNtfs.cpp:146-186, 205-250, 294-326, 348-444, 451-475, 477-559`; `windirstat/FinderNtfs.h:16-28, 43-45, 70-72, 94-104` | `FinderNtfsContext::LoadRoot`, `FinderNtfs::FindNext`, `FinderNtfs::FindFile` | `UseFastScanEngine` 且盘符项时尝试：打开卷，`FSCTL_GET_NTFS_VOLUME_DATA`，打开 `$MFT::$DATA`，`FSCTL_GET_RETRIEVAL_POINTERS`；分页记录表（256/页）、USA fixup、属性解析、extension record 合并；按磁盘顺序与 seek penalty 决定并行/顺序读；根记录 5 与子表缺失则失败回退 | 仅本地 NTFS + 提权卷句柄；私有 MFT 结构解析；缺记录只标 Partial 并跳过；无 USN 增量；非 NTFS/ReFS/远程回退 | `inventory/windows.rs:636-981` 只读 USN：`query_journal`(753)、`read_changes`(791，检查 journal id / wrap)、`enumerate_mft`(914，仅名称与引用，无大小)；`windows.rs:989-1182` `notify` 监听；启用代码检索未发现生产调用点；基础枚举始终目录 API | 拒绝直读 MFT 作基础/空间口径；采用仅保留 USN 作为显式可选加速，失败回退；不要求管理员 | 源码静态核对 + 调用点检索；无 Windows runtime |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/Item.cpp:1404-1405, 1430-1434`; `windirstat/Dialogs/SelectDrivesDlg.cpp:814-822, 1048-1090`; `windirstat/HelpersTasks.cpp:352-371`; `windirstat/WinDirStat.cpp:417-483, 559-567`; `windirstat/Options.h:230` | `CItem::ScanItems`, `CSelectDrivesDlg::OnBnClickedFastScanCheckbox`, `IsElevationActive`, `IsElevationAvailable`, `RunElevated` | `LoadRoot` 失败即清空 Ntfs 上下文并走 FinderBasic；未提权时快速扫描文案提示需要提升；勾选时提示 UAC 并重启；支持启动自动提升；`UseFastScanEngine` 默认 true | 非提权默认配置会先尝试失败再回退；UAC 重启/自动提升增加状态与路径复杂度；提升是进程级启动决定 | 无管理员前提（`inventory/windows.rs:1-7`）；USN 错误返回 `AccessDenied`/`Unsupported`（`windows.rs:648-688`），不阻断基础扫描；无 UAC/提权逻辑 | 采用“加速失败静默回退、结果语义不变”；拒绝默认/自动提权与管理员前置条件 | 源码静态核对；WinDirStat `tests/Scenarios/Devices.ps1:62-90` 标注 `Requires Elevated`（未运行） |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderNtfs.cpp:376-443, 484-515`; `windirstat/FinderNtfs.h:16-28` | `FinderNtfsContext::LoadRoot`（`AttributeData`/`AttributeReparsePoint` 分支）, `FileRecordBase` | 默认流：逻辑=`FileSize`；压缩或稀疏用 `Compressed` 字段，否则 `AllocatedLength`；resident 用对齐 8 的 `ValueLength`；`WofCompressedData` 命名流取分配长度作物理大小；非默认命名流仅 WOF 与 Dropbox ignored 被识别 | 仅 MFT 路径；extension record 只合并部分字段；保留记录 <16 忽略；不处理 ADS 空间；不支持 ReFS | 无 MFT/命名流解析；`windows.rs` 直接使用目录项 AllocationSize；`inventory.rs:121-130` 仅派生 cloud/sparse 标志；无 WOF 物理修正 | 采用空间语义（逻辑/物理分离、WOF/压缩/稀疏修正、ADS 不单独成项）；拒绝 MFT 解析实现 | 源码静态核对 |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/Item.Extended.cpp:896-1014`; `windirstat/Item.cpp:517-528, 530-557`; `windirstat/CsvLoader.cpp:526-553, 628-641`; `windirstat/Item.h:43-48, 77` | `CItem::DoHardlinkAdjustment`, `CItem::GetSizePhysical`, `ScanReport::ScanReport`, `ScanReport::GetFields` | 每盘遍历树按非零 FileId 找重复；组内文件标 `ITF_HARDLINK`，父目录扣除全部链接大小，`<Hardlinks>` 只计组内最大物理大小一次；`GetSizePhysical()` 对 hardlink 返回 0（`ProcessHardlinks` 开）；导出单文件行仍用 raw physical，仅目录行加回 adjustment | 仅同盘；派生快照在原地刷新时整体移除重建；UI 与导出同一文件物理大小口径不同（0 vs raw）；依赖 FileId；跳过 reparse/WSL 子树 | `dupes.rs:1440-1474` 以 `(dev,ino_hi,ino)` 去重，首个代表入候选并记录全部别名；`1094-1150` 输出 `hardlink_paths`；`1173-1190` `hardlink_groups`；`1137-1148` `reclaimable` 排除 `nlink>1` 副本；`accounting.rs:48-110, 165-210` 按三元组去重；Windows 侧 `windows.rs:294-300` `nlink_known=false`，`inventory.rs:746-760` `file_link_count` 暂无调用点 | 采用代表+别名+保守可回收；调整接入 Windows `FileStandardInfo.nlink`，保留 raw 与 attributed 分离；拒绝未校验 inode 去重 | 源码静态核对；MuxLayer `tests/r7_scope_snapshot_test.rs:298-360`、`tests/r9_physical_release_matrix_test.rs` 有相关断言（未运行） |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/Controls/FileTopControl.cpp:21-47, 49-96, 114-138`; `windirstat/Controls/FileTopControl.h:29-35`; `windirstat/ItemTop.h:21-47` | `CFileTopControl::ProcessTop`, `CFileTopControl::UpdateItems`, `CompareBySize`, `CItemTop` | 有界堆保留 `2*limit` 候选；满后仅接收比堆顶更大的项；显示时 `nth_element` 取 topN；刷新按排除根过滤缓存，不足时在扫描结束后全树 refill；用 item 指针 tracker 做行增量 diff；排序键是 logical size，再按指针 | 按逻辑大小而非物理分配排序；绑定 CItem 指针生命周期；缓存为 2 倍 N；refill 遍历整棵树；只服务 UI 视图 | `large.rs:24-25` 上限 `50_000` 候选/`5_000` 结果；`large.rs:29-45` 默认最小 500 MiB、limit 2000；`large.rs:51-74` 同时存 `size_bytes`(allocated) 与 `logical_bytes`；`large.rs:942-1034` 查询排序分页（默认 200、上限 1000，排序第 961 行用 logical 作过滤参考）；`large.rs:596-615` hardlink 别名去重与快照复用 | 采用有界候选+明确上限+稳定身份；调整排序以物理分配为主并显式标注逻辑大小；拒绝把 logical 当可释放空间 | 源码静态核对；MuxLayer `tests/r7_scope_snapshot_test.rs:228-296`（未运行） |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/Item.Extended.cpp:508-510, 634-691`; `windirstat/Item.cpp:1148-1186`; `windirstat/WinDirStat.cpp:128-140` | `CItem::SupportsSpaceItems`, `CItem::CreateSpaceItem`, `CItem::UpdateSpaceItems`, `CDirStatApp::GetFreeDiskSpace`, `CItem::SetDone`, `CItem::UpwardSetUndone` | 仅盘符或管理共享根支持空间项；`GetDiskFreeSpaceEx` 取 total/free；`<Free Space>` 直接显示 free；`<Unknown>` = `total - free - tallied`（`tallied = 物理总量 - free`，负值截 0）；未完成/刷新时先清零，完成后重算 | 残差而非可审计分类（ACL、保留空间、VSS、元数据都混入）；仅卷/管理共享根；依赖同一时刻 statfs；与 hardlink/压缩口径耦合；多根不合并 unknown | `accounting.rs:1-6` 以 `st_blocks*512` 为显示分配并标注 clone 不确定；`candidates.rs:102-140` 有候选级 `unknown_bytes/confidence`；无卷级 free/unknown 伪候选；`disk.rs` 独立做磁盘概览，不进入清理候选/可回收 | 调整（仅卷级展示 residual/unknown，带测量时间与置信度，不进入 `reclaimable`；拒绝把残差当可清理候选） | 源码静态核对 |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/WinDirStatModel.cpp:807-810`; `windirstat/WinDirStatModel.Actions.cpp:1058-1160, 1164-1320, 1437-1460, 1488-1541`; `windirstat/Item.cpp:503-515, 726-756, 1148-1186`; `tests/Scenarios/Refresh.ps1:1-120` | `CWinDirStatModel::RefreshItem`, `StartScanningEngine`, `CItem::PruneNested`, `keepItem`, `applyEntry`, `CItem::UpwardRecalcLastChange`, `CItem::ReconcileScanResult` | `RefreshItem(items)` 启动同一扫描引擎；停旧任务、清理 watcher 失效引用、hardlink 引用归位、`PruneNested` 只留最外层分支、移除 hardlink 派生快照与视图；父目录一次列目录（名称数×20 阈值）或逐项 `FinderBasic(true)` 校验并取新快照；Dir/File 变化替换节点；消失项清理并向上扣减；完成后重读父目录时间与子节点最大值、重算空间项/unknown、重建 hardlink、传播不完整状态 | 子树级全量重枚举而非字节级增量；由用户/ watcher 触发；列目录阈值是启发式；外部并发变更存在窗口；删除/替换在 UI 线程协调 | `snapshot.rs:1109-1121` `IncrementalRefreshPlan`/`plan_incremental_refresh` 只读规划，`snapshot.rs:1472` `apply_incremental_refresh` 原子应用；`snapshot.rs:758-814` `validate_snapshot` 校验 generation/scope；提交 `7d396ba` 专门处理祖先目录 metadata 失效；`tests/r7_scope_snapshot_test.rs:363-400` 覆盖增量刷新与范围失效 | 采用最外层去重、祖先汇总重算、派生快照失效、unknown 重置；调整用 MuxLayer 的只读规划+原子应用替代全子树重扫；拒绝把刷新入口等同全量重枚举 | 源码静态核对；MuxLayer 测试代码存在但未运行 |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/WinDirStatModel.cpp:76-147`; `windirstat/WinDirStatModel.Actions.cpp:1105-1110, 1437-1460, 1508-1522`; `windirstat/Item.Extended.cpp:508-510, 547-560`; `windirstat/Item.cpp:522-528` | `CWinDirStatModel::StartScan`, `QueueContext`, `CItem::GetDriveItems`, `CItem::GetSpaceItems`, `CItem::HasSizePhysical` | 多目标建 `IT_MYCOMPUTER` 伪根，每目标建对应类型根；每卷独立 `FinderBasicContext`/`FinderNtfsContext`/`FinderWslContext`，线程数按远程/MTP 限制；hardlink 调整按 drive 并行；空间项按根创建；含远程根时物理总量 unknown | 卷间不做统一物理去重（硬链接本就不能跨卷）；多根只在 UI 汇总；远程 physical 为空；每卷各自读取 free space | 多根由 scope/roots 表达，无 This PC 伪根；`candidates.rs:255-290` 跨模块按规范化路径合并；`candidates.rs:77-100` `PhysicalObjectId` 含 dev/ino_hi/ino/clone_group；`inventory.rs` 同设备约束 | 采用逐卷上下文、逐根覆盖/错误、显式物理对象身份；拒绝把多根汇总成单一可释放数字或新增伪容器 | 源码静态核对 |
| WinDirStat | ed4d96b | GPL-3.0-or-later | `windirstat/FinderNtfs.cpp:378-402`; `tests/Scenarios/Filesystem.ps1:153-184` | `AttributeData` 命名流解析, `HasIgnoredStream` | MFT 解析默认流；命名流仅识别 `WofCompressedData`（物理大小）与 `com.dropbox.ignored`（标记忽略）；标准目录枚举不把 ADS 当独立项；测试写 `Zone.Identifier` 并断言不成为独立行 | ADS 空间默认不单独计量；仅 MFT 路径识别 Dropbox ignored；标准目录 API 看不到 ADS；删除/移动由 OS 连同文件处理 | `inventory/windows.rs` 只枚举目录项；无 ADS 解析；`dupes.rs`/`rules.rs` 以文件/目录为候选单位；隔离移动整文件 | 采用“不把 ADS 当独立候选”；Batch B 如做 NTFS 增强再识别 ignored 流；拒绝 ADS 伪文件行 | 源码静态核对；WinDirStat 测试存在未运行 |

## 针对指定问题的结论

### 1. Windows 原生枚举与普通用户模式 / 提权模式边界

| 维度 | 普通用户模式（默认） | 提权模式（可选加速） |
| --- | --- | --- |
| 入口 | `FinderBasic`（`windirstat/FinderBasic.cpp:17-226`） | `FinderNtfsContext::LoadRoot` + `FinderNtfs`（`windirstat/FinderNtfs.cpp:146-559`） |
| 触发 | 所有目录；drive 项在 Fast Scan 失败后也回退到它（`windirstat/Item.cpp:1404-1405, 1433-1434`） | `COptions::UseFastScanEngine`（默认 true）+ `IT_DRIVE` 项且 `LoadRoot` 成功 |
| 枚举 API | ntdll `NtQueryDirectoryFile`：`FileIdFullDirectoryInformation(38)` → `FileFullDirectoryInformation(2)` 降级（`FinderBasic.cpp:31-89`） | 直读卷 `$MFT::$DATA` data runs，解析 MFT 记录（`FinderNtfs.cpp:157-203, 294-444`） |
| 身份/大小 | `FileId`（可能 0）+ `AllocationSize`/`EndOfFile`，分配为 0 时补查压缩大小（`FinderBasic.cpp:168-219, 303-306`） | `FileRecordBase` 存 FileId、Logical/Physical、属性、reparse tag；WOF 命名流修正物理（`FinderNtfs.cpp:376-443`） |
| 失败行为 | 错误映射 `ScanOutcome::Partial/Missing/EnumerationError`，保留已发现项（`FinderBasic.cpp:91-99, 228-233`） | `LoadRoot` 返回 false 时清空上下文并静默回退 `FinderBasic`；MFT 缺记录标 Partial 并跳过（`FinderNtfs.cpp:539-543`） |
| 管理员要求 | 无 | 需要能打开卷句柄（通常提权）；UI 标注 elevation required 并发起 UAC（`Dialogs/SelectDrivesDlg.cpp:814-822, 1048-1090`） |
| 配置持久化 | `UseFastScanEngine` 默认 true（`Options.h:230`），非提权时每次先尝试失败再回退 | 勾选时临时保存设置并 `RunElevated` 重启；可记忆自动提升（`WinDirStat.cpp:417-483`） |

**对 MuxLayer 的边界要求**：MuxLayer 不要求管理员、不引入驱动/内核组件；标准模式保持公开 API 的完整能力（身份/分配/重解析/云占位），加速能力（USN）只能作为可选增量线索，失败必须等价回退，不得改变结果语义或要求提权。

### 2. NTFS 扫描与 MFT 加速条件

- **成功条件链**（`windirstat/FinderNtfs.cpp:146-186, 517-525`）：打开卷成功 → `FSCTL_GET_NTFS_VOLUME_DATA` 返回有效 `BytesPerFileRecordSegment` → 打开 `\$MFT::$DATA` 成功 → `FSCTL_GET_RETRIEVAL_POINTERS` 取到 runs（支持 `ERROR_MORE_DATA` 扩容）→ 读到根记录 5 且 `m_parentToChildMap` 有根 → 才置 `m_isLoaded`。否则 `ScanItems` 清空 NTF 上下文并回退（`windirstat/Item.cpp:1404-1405`）。
- **MFT 解析鲁棒性**：MFT 记录固定 512 字节扇区 fixup（USA）校验；记录头/属性边界检查；损坏记录跳过；attribute list/extension records 先分区后合并（`FinderNtfs.cpp:294-326, 485-515`）；根记录缺失时保留 fallback（`517-521`）。
- **I/O 调度**：根据 `IOCTL_STORAGE_QUERY_PROPERTY` 的 seek penalty 决定按磁盘位置顺序读还是并行读 runs（`FinderNtfs.cpp:451-475`）；未完成 run 重试循环。
- **边界**：MFT 只用于本地 NTFS；不解析 ReFS/exFAT/网络；不提供按变更批次的 USN 追增量；直接硬编码 `FILE_RECORD`/`ATTRIBUTE_RECORD` 布局（`FinderNtfs.cpp:19-144`），对格式变化和权限敏感。MuxLayer 的 `usn` 模块只读 `FSCTL_QUERY_USN_JOURNAL`/`FSCTL_READ_USN_JOURNAL`/`FSCTL_ENUM_USN_DATA`（`inventory/windows.rs:636-981`），`enumerate_mft` 只返回引用/父引用/名称/属性/原因，不返回大小；生产扫描路径未调用，保持“可选加速、非空间主口径”。

### 3. RefreshItem / 子树刷新 / 祖先更新

- **入口**：`CWinDirStatModel::RefreshItem` 只是 `StartScanningEngine(std::move(items))`（`windirstat/WinDirStatModel.cpp:807-810`）；每次刷新首先 `StopScanningEngine()`（`WinDirStatModel.Actions.cpp:1058-1060`）。
- **去重与派生状态失效**：watcher 失效引用回退到最近后代/祖先扫描项（`1081-1088`）；`PruneNested` 只保留最外层选中分支（`1094`；`Item.cpp:285-299`）；`IT_HLINKS` 派生项被过滤（`1090-1093`），受影响盘移除 hardlink 快照（`1133-1140`）。
- **保留/更新策略**：对已存在且完成的项优先一次列父目录映射（名称数×20 上限，`1164-1207`），否则逐项 `FinderBasic(true)` 单文件查询（`1258-1290`）；`applyEntry` 逐字段更新属性/reparse/索引/物理与逻辑大小并调用 `ExtensionDataRemove/Add`（`1218-1256`）；消失项在循环后统一 detach（`1292-1365`）；Dir↔File 类型变化用新节点替换（`1237-1243`）。
- **祖先重算**：`UpwardRecalcLastChange` 对当前节点及每个祖先重新读取磁盘目录时间（目录用父目录列表中的时间，盘符用句柄 `GetFileTime`）并与剩余子节点最大时间取 max，无变化则提前停止（`Item.cpp:726-756`）；`UpwardAddSizePhysical/Logical`、`UpwardSubtract...` 负责汇总（`Item.cpp:530-560`）。刷新结束时重算 `recalcParents`（`WinDirStatModel.Actions.cpp:1488`）、重建 space 项（`1494-1505`）、重做 hardlink 调整（`1509-1522`）、调用 `ReconcileScanResult` 传播 partial（`1538-1541`）。
- **限制**：刷新不保留未变化子树中的文件级读取结果（重新枚举），没有哈希/字节级增量；一次列目录的优化是启发式；外部进程与刷新并发时以枚举时刻为准；`UpwardSetUndone` 会先清 unknown 再等完成重算（`Item.cpp:1171-1186`），避免旧残差参与中间态。
- **MuxLayer 对照**：`snapshot.rs:1109-1121, 1472` 已有只读规划 + 原子应用 + generation 校验；应从 WinDirStat 吸收的是“最外层分支去重、派生快照失效、祖先时间/汇总重算、unknown 重置”语义，而不是其全子树重枚举实现。

### 4. Largest Files

- 扫描时在 `ScanBatch::Flush` 中逐文件调用 `CFileTopControl::ProcessTop`（`Item.cpp:99-102`）；堆容量 `2 * limit`，满后只有大于堆顶才替换（`Controls/FileTopControl.cpp:21-47`）；显示时 `nth_element` 截断到 `limit`（`114-118`），并用 `m_itemTracker` 做新增/删除行 diff（`120-146`）。
- 刷新时 `UpdateItems(excluded)` 先移除被排除分支的缓存项（`49-73`），如果缓存不足且扫描已结束则全树 refill（`77-96`）；删除/刷新后不会保留指向已销毁 CItem 的 row（`exclude` 在销毁前执行，`WinDirStatModel.Actions.cpp:1141-1145`）。
- 排序键是 `GetSizeLogical()`，相同时按指针地址（`Controls/FileTopControl.h:29-35`）；即“Largest Files”实际按逻辑大小排序，不是物理分配排序。MuxLayer `large.rs:942-1034` 也应明确区分 logical/physical 排序与标签，避免用户把逻辑大小当可释放空间。

### 5. 空间语义小结

| 概念 | WinDirStat 处理 | 关键位置 |
| --- | --- | --- |
| 逻辑大小 | `EndOfFile`（Basic）/ `FileSize`（MFT） | `FinderBasic.cpp:101, 211-219`; `FinderNtfs.cpp:409, 422` |
| 物理分配 | `AllocationSize`；MFT 用 `AllocatedLength` 或压缩/稀疏 `Compressed` | `FinderBasic.cpp:100, 168-209`; `FinderNtfs.cpp:405-425` |
| 压缩 / WOF | WOF tag 标 COMPRESSED；MFT 另取 `WofCompressedData` 流大小；Basic 只在分配为 0 时 `GetCompressedFileSize` | `FinderBasic.cpp:142-143, 197-209`; `FinderNtfs.cpp:383-391, 411-417` |
| 稀疏 | 属性 `SPARSE_FILE`；MFT 用 `Compressed` 字段；Basic 通过零分配补查 | `FinderBasic.cpp:197-209`; `FinderNtfs.cpp:95-98, 411-417` |
| 硬链接 | 同盘 FileId 归组；父目录扣减，`<Hardlinks>` 统计算一次；UI 单项显示 0，导出保留 raw | `Item.Extended.cpp:896-1014`; `Item.cpp:517-528`; `CsvLoader.cpp:526-553, 628-641` |
| Junction / Symlink / Mount | 读 tag；mount 与 junction 区分；默认排除，可由选项允许跟随；受保护 reparse 不跟随 | `FinderBasic.cpp:137-163`; `Finder.h:66-80, 113-124`; `WinDirStat.cpp:142-151`; `Options.h:140-153` |
| ADS | 不作为独立文件；MFT 仅识别 WOF/Dropbox ignored | `FinderNtfs.cpp:378-402`; `tests/Scenarios/Filesystem.ps1:165-184` |
| Free / Unknown | free 来自 `GetDiskFreeSpaceEx`；unknown 是卷级残差，完成/刷新时重算 | `Item.Extended.cpp:508-510, 634-691`; `WinDirStat.cpp:128-140` |
| 多卷 | 每目标建根，独立扫描上下文；hardlink 按盘调整；space 项按根 | `WinDirStatModel.cpp:110-147`; `WinDirStatModel.Actions.cpp:1437-1460, 1508-1522` |

### 6. MuxLayer 可执行决策

| 决策 | 内容 | 对应 MuxLayer 文件 |
| --- | --- | --- |
| 采用 | 标准模式公开 API 批量枚举 + 逐级回退；失败保留已发现项并标记 partial；不要求管理员 | `crates/muxlayer-cleanup/src/inventory/windows.rs:328-450`; `inventory.rs:674-744` |
| 采用 | `AllocationSize` 为主、异常/零分配/WOF/压缩补查；逻辑/物理分离；永不 `len/512` 伪造物理 | `inventory/windows.rs:257-313`; `inventory.rs:360-439` |
| 采用 | reparse 默认不跟随 + 受保护判定；按 tag 细化 junction/mount/cloud/WOF，另计 `dataless` | `inventory/windows.rs:259-300` |
| 采用 | hardlink 按 `(volume,file_id)` 一个代表 + 路径别名 + 单次计费；Windows 接入 `FileStandardInfo.nlink` | `dupes.rs:1440-1474`; `accounting.rs:48-110`; `inventory/windows.rs:531-562` |
| 采用 | 刷新最外层去重、祖先重算、派生快照失效、unknown 重置；保留 MuxLayer 增量规划/原子发布 | `snapshot.rs:1109-1121, 1472` |
| 调整 | Largest Files 明确 physical 与 logical 桥接，默认按分配空间排序并标注；保持候选/结果上限与稳定 ID | `large.rs:51-74, 942-1034` |
| 调整 | 多根不做伪聚合；每根独立覆盖/partial；unknown 仅卷级观测且不进入 reclaimable | `rules.rs`; `accounting.rs` |
| 拒绝 | 以管理员/直读 MFT 作为基础扫描或空间口径；默认自动 UAC 提权；默认跟随 reparse；ADS 伪文件 | 相关调用点已在 MuxLayer 中不存在或应保持缺失 |

## 验证与未验证

- **已确认（源码级）**：上表所有 file:line、函数/结构体名和逻辑均在固定提交 `ed4d96b` 的只读副本中逐项核对；MuxLayer 对照行逐项对照本地源码（`crates/muxlayer-cleanup/src/inventory/`、`inventory/windows.rs`、`platform.rs`、`dupes.rs`、`accounting.rs`、`large.rs`、`rules.rs`、`protection.rs`、`snapshot.rs` 及 `src-tauri/src/cleanup/fileplans.rs`、`smart_api.rs`）。
- **仓库内测试线索（未执行）**：`tests/Scenarios/Filesystem.ps1:100-184`（junction、symlink、sparse/compressed/WOF/ADS/hardlink）、`tests/Scenarios/Devices.ps1:62-90`（需 Elevated 的可丢弃卷 MFT/基本引擎）、`tests/Scenarios/Refresh.ps1:1-120`（子树刷新、时间戳、祖先）。这些是 WinDirStat 自身的验收脚本，需要 Windows 真机环境，本轮按只读研究约束未运行。
- **未验证 / 风险**：Windows 真机上的 MFT/FileId/AllocationSize/WOF 行为、云占位符、ReFS/exFAT、UNC 9P、UAC 提交流程均未动态验证；MuxLayer 的 Windows `inventory/windows.rs` 仅有静态阅读，未构建或运行 Windows 测试；`crates/muxlayer-cleanup/src/dupes.rs` 在读取期间有未提交改动（新增 `DupFingerprintCache` 等），本报告相关行号以 2027-01-02 读取时工作区为准。
