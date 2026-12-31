# 15 APFS 与 NTFS 计量语义

## 1. APFS（macOS）

| 概念 | 语义 | 当前 MuxLayer | 本轮验证与建议 |
|---|---|---|---|
| `st_size` | 逻辑长度 | 记录为 logical_bytes | 正确，但不是释放空间 |
| `st_blocks * 512` | 已分配 512B 块 | 主口径 allocated | 与 `du -sk` 对齐（实测误差 0.18%） |
| 硬链接 | 多目录项共享 inode | 同次扫描内按 `(dev,ino)` 去重；跨项目/跨模块不去重 | 统一索引 global 去重；删除时按实时 `nlink` 计 freed（代码已做） |
| APFS Clone | 两个 inode 共享数据块（`cp -c`、clonefile） | 无法识别；`clone_uncertain=true`；quarantine purge 仍报全量 freed | 原生枚举可请求 `ATTR_CMNEXT_CLONEID` + `ATTR_CMNEXT_EXT_FLAGS`（`EF_SHARES_ALL_BLOCKS` / `EF_MAY_SHARE_BLOCKS`），按 clone id 去重或标注共享；对删除预检同 clone id 仍被其他文件引用则 freed=0/未知 |
| 稀疏文件 | 不分配块 | `st_blocks` 正确反映；逻辑大小单独 | 本轮：128 MiB 稀疏 `allocated=0, logical=128 MiB`，purge freed=0，正确；需在 UI 明确显示“分配 0 / 逻辑 128 MB” |
| 压缩（APFS/decmpfs） | 逻辑大小 > 分配块 | `st_blocks` 可能反映压缩后块 | 需在真实压缩文件上验证 `st_blocks`；不要用 logical 估算 |
| 本地快照 | 持有旧块 | 未计量 | `tmutil listlocalsnapshots`；快照存在时删除文件不一定释放容器空间；应显示系统级“快照占用/可清除”并对释放验证降级为 uncertain |
| Purgeable / 可清除空间 | 系统可回收缓存 | 未计量 | 通过 `volume_available_capacity`/Disk Arbitration 等只读接口；无法直接删除，只能展示 |
| Time Machine 本地快照 | 同 APFS snapshot | 仅路径名排除 `.timemachine`/`/Volumes` | 需 volume 级识别，不要只靠路径名 |
| APFS 卷组/容器 | 多卷共享容器空间 | scope 用容器去重卷列表（已实现）；`df` 需按容器理解 | 保持；不要将 system/data 卷 used 简单相加 |
| 固件/文件系统保留空间 | `f_bfree - f_bavail` | 未展示 | 可用空间用 `f_bavail`；容量展示区分保留 |
| 云占位文件（iCloud/Dropbox/OneDrive） | `SF_DATALESS`/`st_blocks=0` | 标记 `is_dataless` 并计数；扫描不主动打开内容；PoC 用 `setiopolicy_np` 禁止实体化 | 建议产品扫描启动即设置进程级策略；`getattrlistbulk` 属性与 st_blocks 对齐；云目录/占位符不能被推荐删除 |
| 磁盘镜像/VHDX 等大单文件 | 稀疏可能 | large 标 VM/database 受保护，dupes 跳过 | 正确保守；容器内部空间需专用解析，不通用文件删除 |

## 2. NTFS（Windows）

| 概念 | 语义 | Windows API / 注意 | MuxLayer 现状与建议 |
|---|---|---|---|
| Logical File Size | `EndOfFile` | `GetFileInformationByHandleEx(FileStandardInfo)` / `FILE_ID_BOTH_DIR_INFO.EndOfFile` | 当前 `platform.rs` 把 `len/512` 当 blocks（逻辑当分配），错误 |
| Allocation Size | 实际集群分配 | `FILE_ID_BOTH_DIR_INFO.AllocationSize`；`GetCompressedFileSizeW` 取压缩后实际分配（稀疏/压缩）；`FILE_STANDARD_INFO.AllocationSize` | 必须以 AllocationSize 为主，而不是 `file_size`/512；cluster size 由 `GetDiskFreeSpaceW` 获取仅用于估算 |
| Cluster Size | 4 KiB 常见，4K/64K 等 | 不同卷不同；ReFS/FAT/exFAT 各异 | 不要硬编码 512；用卷 API |
| 稀疏文件 | Sparse Flag | `FILE_ATTRIBUTE_SPARSE_FILE` + AllocationSize | 建议计入分配口径；需真机验证 `AllocationSize` 与 `GetCompressedFileSize` 差异 |
| NTFS 压缩 / WOF | Compressed / WofCompressedData | `FILE_ATTRIBUTE_COMPRESSED`（WOF 可能缺属性，WinDirStat 会补判 `IO_REPARSE_TAG_WOF`）；`GetCompressedFileSize` 兜底 | 单凭目录项 AllocationSize 可能不准，按 WinDirStat 经验对 0/异常分配值补查 |
| 硬链接 | 同一 FileId | `FileId`（64-bit file reference）+ VolumeSerial/Volume GUID 唯一 | 当前 `nlink=1, dev=ino=0` 完全去重失败；PoC 需用 FileId 做全局去重（并区分 0 无效值） |
| Reparse Point / Junction / Symlink | 重解析点 | `FILE_ATTRIBUTE_REPARSE_POINT` + tag（`MOUNT_POINT`/`SYMLINK`/`CLOUD`/`WOF`）；不要跟随 | 当前无任何实现；PoC 计数不跟随；必须防止跨卷/循环/越权 |
| Alternate Data Streams | 多流共享文件 | 目录枚举不含 ADS；需 `FindFirstStreamW` 等 | 不纳入空间主口径，但删除/移动需保留；扫描无需打开内容 |
| OneDrive / Cloud Placeholder | 占位/按需下载 | `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`/`OFFLINE` + cloud reparse tag；不能触发下载 | 当前仅 macOS `SF_DATALESS`；Windows 需识别并跳过实体化/读取 |
| WinSxS / Component Store | 硬链接密集、系统组件 | 大量硬链接到 System32；不能删除 | 必须系统保护；只读展示 |
| Volume Shadow Copy (VSS) | 快照持有块 | 删除文件可能不释放空间 | 需通过 VSS API 检测；释放验证标 unknown |
| Reserved Storage | 保留空间 | 系统设置 | 仅展示，不删除 |
| Recycle Bin | 每卷 `$Recycle.Bin` | SID 子目录、`$I`/`$R` 配对 | 清理/恢复需 Shell API 或正确解析；当前无实现 |
| WSL / Docker VHDX | 稀疏虚拟盘，内部空间≠宿主释放 | 需解析 ext4/内部文件系统或工具命令 | 不得直接删除 VHDX/运行中容器数据；作为 L3 受保护/工具专用 |
| ReFS | 与 NTFS 不同 | 无 8.3 名、FileId 语义不同、无 USN/MFT 同构 | 兼容模式：标准目录枚举；不要假设 NTFS 能力 |
| exFAT / FAT32 | 无权限 ACL、无 FileId 硬链接、无 USN | AllocationSize 可用但簇大；时间精度低 | 兼容模式；明确无硬链接/日志；增量回退全量 |
| 外接/网络盘 | 延迟/断连/权限 | 只读/离线/重新挂载；SMB 无 USN/MFT | 默认不自动扫或提示；增量标记 invalid 后回退 |
| Long Path (>260) | `\\?\` 前缀/长路径支持 | `CreateFileW` 用扩展路径；避免截断 | 全链路 `Wide`/`\\?\`；测试超长中文路径 |
| Access Denied | ACL / 管理员 | 记录错误样本并标记 partial；不声称完整 | 当前 macOS 已有错误分类；Windows 需同等级分类 |
| MFT / USN Journal | NTFS 专属增量/全量线索 | `FSCTL_ENUM_USN_DATA`/`FSCTL_READ_USN_JOURNAL`（需卷句柄通常管理员）；`USN_RECORD_V2` 文件引用+父引用+原因位；Journal ID/NextUsn/LowestValidUsn/删除重建/wrap；非 NTFS 不可用 | 当前无；作为**增强模式**（用户显式授权），不默认依赖；MFT 不能直接给精确分配大小（需属性补查），必须保留标准模式 |

## 3. 对 MuxLayer 的要求

1. 统一 `DiskAccounting` 指标：`logical_bytes / allocated_bytes / shared_bytes(硬链接+clone) / reclaimable_estimate / freed_observed`，并带 `accounting_confidence`（exact / estimated / uncertain / unsupported）与 `fs_type`。
2. macOS：主口径 `st_blocks*512` + 硬链接去重；clone 检测可选但必须降低 confidence；quarantine purge 若无法证明独占块，应将 `freed_bytes` 标为估算或 0 并单独记录 `shared/uncertain_bytes`。
3. Windows：必须使用 AllocationSize/压缩大小与 FileId；未支持能力时返回 `unsupported`，禁止用 `len/512` 伪分配值。
4. 所有“释放空间”必须区分估算与实际测量（`df`/`statfs` 前后差），并发写入时给出不确定标记。
