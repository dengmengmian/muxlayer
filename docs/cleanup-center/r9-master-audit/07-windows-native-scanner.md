# 07 Windows 原生扫描器审计与方案

## 1. 当前 Windows 代码真实状态（CONFIRMED）

运行 `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc`：

- **失败，15 个编译错误**：
  - `rustunits.rs:31` `std::os::unix::fs` 无条件使用（`E0433`）；
  - `disk.rs:178,203` `rustix::fs` 在 Windows target 不存在（`E0433`，rustix 仅支持 Unix）；
  - `rustunits.rs:112,114,572,573,744,745,770,830,831,841,842` 直接调用 `MetadataExt::mtime/mtime_nsec/dev/ino` 等 trait（Windows 未实现同 trait 或未导入）共 12 个 `E0599`。
- 即使修到可编译，语义仍错误：
  - `platform.rs:25-76` 非 Unix：`meta_dev=0`、`meta_ino=0`、`meta_nlink=1`、`meta_blocks = ceil(file_size/512)`（把逻辑大小当分配空间）；
  - `fsmeta.rs:61-108` 同样返回 dev=0/ino=0/nlink=1/blocks=len/512、`flags=0`、`is_dataless=false`；
  - `tree.rs`、`fileops.rs`、`fs_safety.rs` 非 Unix 全部是 stub：分区快照/删除/隔离/恢复返回 `unsupported_platform`；
  - `dupes.rs` 非 Unix `nlink=1` 硬链接无法识别、`comparing` 用 `FileExt`/Unix 假设（部分 cfg 已处理）；
  - `proc.rs` 非 Unix `kill_own_process_group` 仅 `child.kill()`（不杀孙进程）；
  - Tauri `src-tauri/src/cleanup/platform.rs`：`running_apps()` 返回空且 `known=false`；`pick_folder`/`reveal_in_finder`/`mdls` 等非 macOS 分支返回错误或空；`app.rs`/`startup.rs`/`rules.rs` 全部是 macOS 路径/`~/Library`/LaunchAgents/Info.plist。
- 仓库 CI `release.yml` 虽有 `windows-2022` matrix 与 `x86_64-pc-windows-msvc`，但 `agentgate-serve` 归档（网络 CLI）与本清理 crate 未接入测试；Windows 上没有可验证的 cleanup 构建/测试门禁。
- 结论：**Windows 不是“未来可选扩展”，当前连编译基线都不成立**；需求要求的双平台清理引擎必须从平台抽象与数据模型层面重建该分支。

## 2. 官方 API 与文件系统调研

### 2.1 标准用户模式（默认，不要求管理员）

| 能力 | API | 说明 |
|---|---|---|
| 批量目录枚举（Win32 文档 API） | `FindFirstFileExW` + `FindNextFileW`，`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH` | 只返回 `WIN32_FIND_DATAW`（大小/属性/时间/短名），**不含 AllocationSize/FileId**，需要额外按文件查询，性能一般但兼容所有 FS |
| 批量目录枚举（NT 内核 API） | `NtQueryDirectoryFile` + `FileIdFullDirectoryInformation(38)` / `FileIdBothDirectoryInformation(10)` | 一次取 name/attr/EndOfFile/AllocationSize/FileId（WinDirStat 采用，128 KiB 本地/64 KiB UNC 缓冲）；需动态从 `ntdll.dll` 获取，`STATUS_INVALID_INFO_CLASS`/`NOT_SUPPORTED` 回退；不是公开 Win32 契约，必须保留标准回退 |
| 批量目录枚举（公开 Win32 信息类） | `CreateFileW(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT)` + `GetFileInformationByHandleEx(FileIdBothDirectoryInfo=10 / FileIdExtdDirectoryInfo=19 等)` | 公开文档 API，返回 `FILE_ID_BOTH_DIR_INFO`：`EndOfFile`（逻辑）、`AllocationSize`（分配）、`FileId`、`FileAttributes`（DIRECTORY/REPARSE_POINT/SPARSE/COMPRESSED/OFFLINE/REPARSE_ON_DATA_ACCESS）。本轮 PoC 采用此路径，交叉编译通过 |
| 单文件补充 | `GetFileInformationByHandleEx(FileStandardInfo)`、`GetCompressedFileSizeW`、`GetFileSizeEx`、`GetFileInformationByHandle` | AllocationSize 异常/为 0/压缩/WOF/稀疏时补查；VolumeSerialNumber |
| 硬链接/文件身份 | `FileId`（64-bit File Reference）+ VolumeSerialNumber/Volume GUID (`GetVolumeInformationByHandleW`) | 同一卷内唯一；ReFS 语义不同；非 NTFS/FAT 上 FileId 可能为 0 → 不能去重时明确 unsupported |
| Reparse Point | `FILE_ATTRIBUTE_REPARSE_POINT` + `ReparseTag`，`FSCTL_GET_REPARSE_POINT` | 不跟随 symlink/junction/cloud；区分 `MOUNT_POINT`/`SYMLINK`/`CLOUD`/`WOF`；防循环/跨卷 |
| 文件变化监听 | `ReadDirectoryChangesW` | 缓冲区溢出 (`ERROR_NOTIFY_ENUM_DIR`) 需全量重扫；不持久化（重启丢失）；不适合跨重启增量 |
| 权限/共享 | `CreateFileW` 共享模式 `FILE_SHARE_READ|WRITE|DELETE`；`FILE_READ_ATTRIBUTES` 最小权限 | 不读取内容；Access Denied 记错误/partial；不绕过 ACL |

### 2.2 增强模式（用户显式授权 + 管理员 + NTFS）

| 能力 | API | 限制 |
|---|---|---|
| USN Journal 实时变更 | `FSCTL_READ_USN_JOURNAL`（`READ_USN_JOURNAL_DATA_V1`：StartUsn, ReasonMask, ReturnOnlyOnClose, Timeout, BytesToWaitFor, UsnJournalID, MinMajor/MaxMajor） | 需卷句柄（通常管理员）；Journal ID 变化/删除重建、`LowestValidUsn`、wrap、记录丢失（`USN_REASON_*` + 重新同步）；非 NTFS 不可用 |
| USN 全量枚举 | `FSCTL_ENUM_USN_DATA`（`MFT_ENUM_DATA_V0`）+ `USN_RECORD_V2`（FileReferenceNumber/ParentFileReferenceNumber/Usn/Reason/Attributes/FileName） | 只给 MFT 记录与父引用，**不含大小/分配空间**，需补查目录项/属性；不是空间统计主口径 |
| 持久 Journal ID / NextUsn | `FSCTL_QUERY_USN_JOURNAL` → `UsnJournalID, LowestValidUsn, NextUsn` | 持久化 cursor 必须校验 journal id 未变且 start>=lowest；否则全量重建 |
| MFT 直读 | 打开 `X:\$MFT::$DATA` 读 `FILE` 记录（USA fixup、属性、data runs） | WinDirStat 用于整卷快速树；管理员/只读卷/ReFS/加密/压缩/extension records 极其复杂，MFT 也不能直接提供精确克隆/压缩空间，**只作可选实验/候选索引** |
| 卷/文件系统信息 | `GetVolumeInformationByHandleW`（FS 名称）、`GetDiskFreeSpaceW`（cluster）、`GetDiskFreeSpaceExW`、`IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS` | 区分 NTFS/ReFS/exFAT/FAT32/网络；不要假设 NTFS |
| VSS/Reserved Storage | WMI/VSS API 只读 | 只展示，不删除 |

### 2.3 兼容模式（降级路径）

- 非 NTFS（exFAT/FAT32/ReFS/网络/外接）：使用标准 `GetFileInformationByHandleEx` / `FindFirstFileExW` 枚举；无 FileId 时以规范化路径作为弱身份（明确标 `identity=weak`），硬链接去重 unsupported，增量仅 mtime 重扫，不依赖 USN/MFT。
- 权限不足：跳过并计错误样本，标 partial；不因管理员缺失失败整个扫描。
- 长路径：统一 `\\?\` 扩展路径 + UTF-16 宽 API；不截断；保留卷 GUID 前缀 `\\?\Volume{GUID}\` 处理重挂载身份。
- 云占位符：识别 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`/`OFFLINE` + cloud reparse tag，只统计占位/不触发下载（PoC 里只打开目录与读属性，不打开数据流）。

## 3. 本轮 Windows PoC 与验收包

- `scripts/cleanup-engine-audit/windows-native-scanner/`（零第三方依赖，raw FFI）：
  - `scan <path> [threads]`：`CreateFileW(FILE_FLAG_BACKUP_SEMANTICS|OPEN_REPARSE_POINT)` + `GetFileInformationByHandleEx(FileIdBothDirectoryInfo)` 批量枚举；有界 worker 池；统计 dirs/files/reparsePoints/logicalBytes/allocatedBytes/sparse/compressed/errors/enumerations/entries/fileIdsSeen；不跟随 reparse；不写。
  - `usn <C>`：`CreateFileW(\\.\C:)` → `DeviceIoControl(FSCTL_ENUM_USN_DATA)` 只读枚举 MFT 记录数（管理员 + NTFS；失败返回结构化 error）。
  - 交叉编译：`cargo check --target x86_64-pc-windows-msvc --offline` **通过**（结构体偏移编译期 assert：`FileId` offset 96、`FileName` offset 104）。
  - **未执行的限制**：PoC 的硬链接全局去重 TODO（当前只统计 `fileIdsSeen`，未做全局 FileId 去重/无 volume serial 组合）；它只用于接口/性能验证，不是生产实现。真机首次运行必须验证 `FileIdBothDirectoryInfo` 字段偏移/分配大小语义/ReFS 行为。
- `scripts/cleanup-engine-audit/windows/acceptance.ps1`：Windows 真机只读验收脚本（环境采集、受控夹具含硬链接/稀疏/尝试 symlink、运行 scan 检查 JSON、可选 USN 权限分支、可选 `-FullVolumeRoot` 只读卷扫描）。`scripts/cleanup-engine-audit/windows/README.md` 不另建，步骤见 28 号文档。
- 环境现状：当前 macOS 无 Windows 真机/VM/远程 runner；`WINDOWS_NATIVE_RUNTIME = BLOCKED`，所有 Windows 运行结果必须标 NOT_EXECUTED/BLOCKED，不能用交叉编译或 macOS PoC 冒充通过。

## 4. 三类能力分层设计（纳入 R9.1/R9.2）

| 模式 | 触发 | 枚举 | 身份 | 空间 | 增量 | 权限 |
|---|---|---|---|---|---|---|
| 标准模式（默认） | 所有用户 | `GetFileInformationByHandleEx(FileIdBothDirectoryInfo)`，回退 `FindFirstFileExW(InfoBasic+LargeFetch)` | `VolumeGUID+FileId`（不可得则 weak path） | `AllocationSize` + `GetCompressedFileSizeW` 补查 + sparse/compressed 标记 | 无（重扫；或 ReadDirectoryChangesW 仅进程内） | 普通用户 |
| 增强模式 | 用户显式开启 + 管理员 + NTFS | 目录枚举 + `FSCTL_ENUM_USN_DATA` 建 MFT 映射 + `FSCTL_READ_USN_JOURNAL` 增量；可选 MFT 直读实验 | 同标准（FileId） | 目录/属性补查；MFT 不作为空间真相 | 持久化 `(VolumeGUID, JournalID, NextUsn)` + journal 失效检测 | 管理员 |
| 兼容模式 | 非 NTFS / 权限不足 / 网络卷 / USN 不可用 | 标准 API；网络卷降缓冲区/超时 | weak path 或 unsupported | `GetCompressedFileSizeW`/AllocationSize 能拿多少拿多少，不能拿则 unknown | 不可用→全量；外接卷重挂载用 VolumeGUID 判定 | 普通用户 |

## 5. 必须补齐的 Windows 生产前提

1. 修复 `muxlayer-cleanup` Windows 编译（15 错误）；把 Unix-only 模块拆成 `platform/{macos,windows,stub}` trait 接口，而不是 `#[cfg(not(unix))]` 拼 stub。
2. 实现 Windows 身份/计量（AllocationSize/FileId/VolumeSerial/Reparse/Sparse/Compressed）并替换 `platform.rs`/`fsmeta.rs` 的错误默认值。
3. 实现 Windows 安全执行链：fd 相对不可用，需用 NT handle + `NtSetInformationFile`/`SetFileInformationByHandle(FileDispositionInfo)` 或带 reparse point 检查的路径操作 + 隔离区同卷 MoveFileExW；必须防止 junction/symlink 逃逸与 TOCTOU；恢复/清除语义与 macOS 对齐。
4. Windows 保护策略：`%SystemRoot%`、`%ProgramFiles%`、`%ProgramData%`、`%SystemDrive%\$Recycle.Bin`、`System Volume Information`、WinSxS、WindowsApps、注册表/服务/任务计划，以及云占位/无权限路径。
5. 规则：Windows 开发栈（VS/MSBuild/NuGet/.NET/CMake/SDK/Chocolatey/Scoop/winget/WSL）、应用发现（Registry/MSI/AppX/Store/便携）、清理规则（Temp/浏览器/更新缓存/回收站/开发产物）。
6. 按 28 号文档执行真机验收后，WINDOWS_NATIVE_RUNTIME 才能从 BLOCKED 变更。
