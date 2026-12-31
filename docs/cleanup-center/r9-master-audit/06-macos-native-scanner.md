# 06 macOS 原生扫描器审计与 PoC

## 1. 现有实现问题

- `disk.rs::scan_dir_node`（`disk.rs:886-1055`）：递归单线程；每个目录 `read_dir` 后对**每个条目**调用 `fs::symlink_metadata`（`disk.rs:954`），之后还要构建 `DiskNode`、共享快照和全局 `seen_inodes` HashSet。
- 开发扫描 `scan.rs::size_project`（`scan.rs:452`）：`walkdir` + 每个文件 `entry.metadata()`，与 discovery 重复遍历。
- 没有 `getattrlistbulk(2)`，没有 `O_NOFOLLOW` 批量目录枚举，没有对 `SF_DATALESS`/云文件做进程级“禁止实体化”策略（仅事后 `flags & 0x4000_0000` 标记）。
- 同机实测：MuxLayer 磁盘分析 HOME 87.1 s / 2.38M 文件（2,918,609 次 metadata lookup，峰值 RSS 115 MB）；磁盘分析 `/` 101.2 s / 3.5M 文件（4,354,318 次 lookup，`time -l` 356 MB）。

## 2. 平台 API 调研（Apple SDK 头文件 / libc）

来源：本机 `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/usr/include/sys/attr.h`、`sys/unistd.h`（`getattrlistbulk` 自 macOS 10.10 / iOS 8）。

- `int getattrlistbulk(int dirfd, void *attrlist, void *attrbuf, size_t attrBufSize, uint64_t options)`：一次系统调用返回目录中**多条**记录，每条记录包含长度、实际返回的属性位图、按位序紧凑排列的属性值。
- 必须请求 `ATTR_CMN_NAME | ATTR_CMN_RETURNED_ATTRS`（`ATTR_BULK_REQUIRED`）；每条记录起始 8 字节对齐；记录内属性按 4 字节对齐（`attrreference_t` 8 字节、`timespec` 16 字节、`uint64` 8 字节但按 4 字节边界打包，需非对齐读取）。
- 本次 PoC 请求：`ATTR_CMN_RETURNED_ATTRS | NAME | DEVID | OBJTYPE | MODTIME | FILEID`，文件属性 `ATTR_FILE_LINKCOUNT | ALLOCSIZE | DATALENGTH`；未命中属性通过 returned bitmap 判断（目录通常没有 file 属性）。
- 失败语义：`ENOTSUP`/`EOPNOTSUPP`/`EINVAL`/`ENOSYS` 需回退 `read_dir`；`EINTR` 重试；`EACCES` 可降级为 list-only 属性（只拿 name/type/fileid，不再取 size）。
- 云文件：`setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, IOPOL_MATERIALIZE_DATALESS_FILES_OFF)` 可在进程级禁止 dataless 文件实体化（2DriveScan 也采用同样调用）。
- APFS 克隆：`ATTR_CMNEXT_CLONEID` + `ATTR_CMNEXT_EXT_FLAGS`（fork 属性，需 `FSOPT_ATTR_CMN_EXTENDED`；`EF_SHARES_ALL_BLOCKS`/`EF_MAY_SHARE_BLOCKS`）可识别共享块；不是 `getattrlistbulk` 的默认 common 属性，MuxLayer 当前完全没有。
- `getattrlistbulk` 不直接提供 `st_blocks`；`ATTR_FILE_ALLOCSIZE` 是数据 fork 分配大小，稀疏/克隆/压缩语义需与 `st_blocks*512` 对齐验证（本轮实测在普通/稀疏/硬链接/克隆夹具上与 `st_blocks*512` 一致）。

## 3. PoC 实现

源码：`scripts/cleanup-engine-audit/macos-native-scanner/`（独立 crate，只读，无生产代码依赖）。四种实现共享同一计数语义：

- 不跟随符号链接；不跨 `dev`；
- 符号链接计数 0 字节；常规文件累加 `allocated`（512B 块字节）+ 逻辑长度；
- `nlink>1` 的多链接文件全局按 `(dev, ino)` 去重：只计首次出现，其余记 `hardlinkDupes`；
- 记录：`dirs, files, hardlinkDupes, symlinks, other, logicalBytes, allocatedBytes, errors, metadataCalls, bulkCalls, wallMs, cpuUserMs, cpuSysMs, peakRssKb`。

实现：
1. `std-serial`：`read_dir` + `symlink_metadata` 每项，单线程 `VecDeque`。
2. `std-parallel`：同样枚举，bounded worker pool（Condvar 队列）按目录并行。
3. `bulk-serial`：`getattrlistbulk` + 256 KiB 对齐缓冲，失败回退 `std`；单线程。
4. `bulk-parallel`：`getattrlistbulk` + 有界并行。

**正确性校验**：在 `/private/tmp/muxlayer-r9-fixtures` 构造普通文件/硬链接/稀疏/APFS clone/符号链接/unicode 文件名夹具，四实现与 `muxlayer-cleanup::accounting`、`disk::scan_disk_scope` 的 `allocatedBytes/logicalBytes/files/symlinks/hardlinksDeduped` 完全一致（例：`difficult` 夹具 `allocated=36864, logical=16802516, files=5, hardlinks=1, symlinks=2`）；在仓库目录与 HOME 上四实现互相一致（HOME 各次运行 ±3 文件/±16 MB 来自并发系统写入，非原子快照）。PoC 初版硬链接去重条件写反，被 `accounting` 对照与 `find|stat|uniq` 手工核对发现并修正——保留此记录说明交叉验证有效。

## 4. 基准结果

### 4.1 受控夹具（3 次运行中位数，4 线程）

| 夹具 | 文件/目录 | std-serial | std-parallel | bulk-serial | bulk-parallel | 加速比（serial→bulk-parallel） |
|---|---:|---:|---:|---:|---:|---:|
| many_small (40k 文件/3.2k 目录) | 40,000 / 3,200 | 110 ms | 37 ms | 66 ms | **24 ms** | 4.6× |
| wide (20k 文件单目录) | 20,000 / 0 | 33 ms | 33 ms | 21 ms | **21 ms** | 1.6× |
| deep (100 层深度) | 500 / 100 | 4 ms | 5 ms | 3 ms | **3 ms** | 1.3× |
| node_modules_like (9k 文件) | 9,000 / 301 | 19 ms | 7 ms | 14 ms | **5 ms** | 3.8× |
| rust_target_like (9.6k 文件) | 9,600 / 246 | 20 ms | 7 ms | 13 ms | **4 ms** | 5.0× |
| os_semantics（硬链接/稀疏/clone/符号链接） | 3 / 1 | 0 ms | 0 ms | 0 ms | 0 ms | 一致 |

四实现所有夹具的 `allocatedBytes/logicalBytes/files/hardlinkDupes/symlinks` 完全一致。

`os_semantics` 实测：`files=3`（`plain.bin`、`sparse.bin`、`plain-clone.bin`；硬链接去重 1）、`symlinks=1`、`allocatedBytes=16384`、`logicalBytes=33570816`（32 MiB 稀疏 + 2×8 KiB 普通/clone）。`du -sk` = 16 KiB（分配块）；`du -sk -A` = 32.02 MiB（逻辑大小）——与 MuxLayer 的 `allocated`/`logical` 口径一致；APFS clone 被两个文件各计一次（physical 共享未扣除）。

### 4.2 真实仓库目录（76k 文件/92.8 GB 逻辑，3 次中位数）

| 实现 | 耗时 | metadata syscalls | bulk calls | 峰值 RSS |
|---|---:|---:|---:|---:|
| std-serial | 817 ms | 176,073 | 0 | 11.2 MiB |
| std-parallel (4) | 623 ms | 176,073 | 0 | 12.1 MiB |
| bulk-serial | 287 ms | 0 | 14,395 | 11.2 MiB |
| bulk-parallel (4) | **135 ms** | 0 | 14,395 | 16.3 MiB |

四实现字节完全一致：76,293 文件（去重 91,368 个硬链接）、7,250 目录、1,161 符号链接、67,924,598,784 分配字节；与 `muxlayer accounting`（804 ms）一致；MuxLayer `accounting` 比 bulk-parallel 慢 6.0×。

### 4.3 真实开发目录 `~/Develop/app`（1 次运行，4 线程，约 122 GB 分配）

| 实现 | 耗时 | CPU user/sys | 峰值 RSS |
|---|---:|---:|---:|
| std-serial | 19,262 ms | 284 / 6,706 ms | 16.4 MiB |
| std-parallel | 5,327 ms | 355 / 8,406 ms | 19.1 MiB |
| bulk-serial | 14,730 ms | 45 / 3,612 ms | 16.3 MiB |
| bulk-parallel | **3,896 ms** | 54 / 3,984 ms | 18.1 MiB |

630,637 文件 / 64,141 目录 / 91,665 硬链接 / 7,682 符号链接 / 122,151,206,912 分配字节（四实现一致）；2 个权限错误。

### 4.4 真实 HOME（`/Users/<user>`，1 次运行，4 线程）

| 实现 | 耗时 | CPU user/sys | metadata syscalls | bulk calls | 峰值 RSS |
|---|---:|---:|---:|---:|---:|
| std-serial | 109.8 s | 1,196 / 30,722 ms | 2,918,538 | 0 | 46.6 MiB |
| std-parallel | 34.1 s | 1,549 / 39,989 ms | 2,918,548 | 0 | 40.2 MiB |
| bulk-serial | 98.7 s | 264 / 20,870 ms | 0 | 660,134 | 48.3 MiB |
| bulk-parallel | **31.8 s** | 331 / 25,573 ms | 0 | 660,129 | 48.5 MiB |

约 238 万文件 / 37.9 万目录 / 10.6 万硬链接去重 / 5.2 万符号链接 / 242.0 GB 分配字节。MuxLayer 磁盘分析同一 HOME（`$HOME`）87.1 s、峰值 RSS 115 MB —— **bulk-parallel 比当前产品磁盘扫描快 2.7×，内存约 1/2.4**。注意：本轮未清理系统缓存/重启，所有结果为“近似热缓存”条件下；但 HOME 31.8 s 绝对时间仍远高于 15 s 目标，说明单靠 bulk+并行不足以秒级扫完 240 万文件，还需要跳过无关范围（系统/应用/缓存元数据）与持久增量索引。

### 4.5 关键观察

1. **并行收益 > 批量**：在真实 HOME 热缓存下 std-parallel（34.1 s）≈ bulk-parallel（31.8 s）；bulk-serial（98.7 s）仅比 std-serial（109.8 s）快约 11%。原因是每目录 `getattrlistbulk` 仍需 `open/close` 每个目录 + 串行等待 syscall 延迟；而并行隐藏了延迟。但 bulk-parallel 的 syscall 数量从 2.9M 降到 660k，CPU sys 时间从 30.7 s 降到 20.9 s（serial）/25.6 s（parallel），对高并发/低延迟设备（尤其是网络卷/外置盘）更有价值，且是正确请求属性、避免每文件路径拼接/stat 的长期基础。
2. **`open` 目录也是成本**：HOME 有 37.9 万目录，bulk 调用 66 万次（含重试/补充），每目录 open + 多次 bulk。优化方向：目录 fd 复用/批量属性、并行深度控制、避免对无价值范围（Library 内部非目标）全量枚举。
3. **内存**：PoC 不保存条目树，只保留全局 `seen_inodes`（HOME 10.6 万条）与目录队列，RSS <50 MB；MuxLayer 磁盘扫描保存 36–48 万 UI 节点 + 46.8 万快照目录 + 3.35M inode 集合，RSS 115–356 MB。百万级文件需要分片/持久化，而不是全量内存树。

## 5. 建议

- 引入平台原生枚举层：macOS `getattrlistbulk`（含属性裁剪、ENOTSUP 回退、`setiopolicy_np` 禁云下载、可选 clone 属性）；核心统计统一收口到“一次枚举 → 计数/索引”。
- 有界并行（按 CPU 与目录深度/任务队列限制，避免 4 线程打满 SSD 造成 UI 卡顿），但保留单线程可测试性。
- 不把 `ATTR_FILE_ALLOCSIZE` 直接当 `st_blocks*512` 的同义词：需在压缩/克隆/网络卷上单独验证；clone 共享块必须显式标记为不确定或不重复计数。
- 持久化后，首次全盘扫描允许 30–60 s 量级，但首批结果必须在发现早期流式产出（不能等 9 s discovery 结束）。
