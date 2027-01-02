# 03 · ncdu 源码研究报告（Batch A Final v2）

## 结论摘要

1. **ncdu 2.x 是“紧凑内存模型 + 紧凑二进制快照 + 按目录按需浏览”**：常规文件在内存里是 `Entry(24B) + 名字 + NUL`，目录 `Dir(64B) + 名字`，硬链接 `Link(60B) + 名字`，扩展信息 `Ext(19B)` 可选；不存完整路径，只在每个节点内联 basename，路径按 `parent` 链即时拼接。
2. **目录聚合是预计算的**：每个 `Dir` 维护 `size/blocks/items/shared_size/shared_blocks`，其中 `size` 为目录内“只计一次的物理占用”，`shared_*` 为仍有目录外引用的硬链接占用；二进制导出把 `cumasize/cumdsize/items/shrasize/shrdsize` 直接写进目录记录，浏览大目录树时**不需要读子树**就能显示大小/条目数/共享量。
3. **二进制格式（binfmt）是分块 + zstd + 尾部索引**：数据块头部 `(4B id/len + 4B block_num + zstd 体 + 4B footer)`，块大小随块号从 64KiB 增长到 2MiB；尾部追加索引块（每块 8B `(offset<<24)|len`）和 8B `root_itemref`。读取端把索引一次性读入，用 **8 块 LRU 解压缓存**随机访问；每个节点用 `(block_num<<24)|offset` 的 itemref 定位，子项通过 `prev`/`sub` itemref 链表连接。
4. **浏览一个目录需要读的记录数 = 该目录子项数 N（+ 当前目录已读的 1 条目录记录）**：父目录记录的 `sub` 指向子项链表头，每个子项一条 itemref，`bin_reader.get` 逐条解码；同一目录的子项在写入时可能被分散到多个块（源码 TODO 明确承认），跨块时依赖 8 块缓存，最坏会反复解压。
5. **对 MuxLayer 最有价值的三点是**：按目录聚簇的块布局、目录级预计算聚合 + 根引用随机访问、以及有界解压缓存；ncdu **没有增量/事务世代概念**（刷新是整棵当前目录重扫，`zeroStats` 后重填），因此不适合替换 MuxLayer SQLite 增量索引，只适合作为“由索引派生的只读紧凑快照/导出格式”的实验方向。
6. **许可**：MIT（`LICENSES/MIT.txt`、各源文件 SPDX 头）；运行时依赖 `libzstd` 与 `ncurses`（仓库未附它们的许可文件）。

---

## 元信息与许可

| 项目 | 值 | 证据 |
| --- | --- | --- |
| 仓库 | `ncdu`（ncdu-zig，2.x） | `/private/tmp/muxlayer-r9-a3-src/ncdu` |
| 提交 | `1b3d0a670e730b338de6b716e2a60cf86351e44b` | `git rev-parse HEAD` |
| 版本 | 2.9.2 | `src/main.zig:4`、`ChangeLog:4` |
| 主许可 | MIT（SPDX：Yorhel） | `README.md:1-4`、`src/model.zig:1-2`、`LICENSES/MIT.txt` |
| 外部依赖 | 需 Zig 0.14/0.15、POSIX、ncurses、libzstd | `README.md:14-18`、`build.zig`；仓库内仅见 `LICENSES/MIT.txt`，未附第三方许可文本 |
| 语言/规模 | Zig，约 6.8k 行（不含 build.zig） | `src/*.zig` 行数统计 |

---

## 对比表（项目：ncdu）

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ncdu (N1) | 2.9.2 (1b3d0a6) | MIT | `src/model.zig:65`; `src/model.zig:193`; `src/model.zig:255`; `src/model.zig:324`; `src/model.zig:329`; `src/mem_sink.zig:15` | `Entry` / `Dir` / `Link` / `File` / `Ext` / `mem_sink.Thread.arena` | `Entry=24B`；`Dir=64B+name`；`Link=60B+name`；`File=24B+name`；`Ext=19B` 可选；全部 `align(1)`、名字内联在结构体尾部、每节点一次 arena 分配；`Entry.pack` 打包 `etype+isext+blocks(u60)`，`Dir.pack` 打包 `dev(u30)+err+suberr` | 条目从不单独释放（进程退出才回收）；扫描期每个目录还有临时 `entries` 哈希表与全局 `inodes` 表；`extended` 约 +30% 内存（`ncdu.1:127`）；无 inode/clone 字段（硬链接另用 Link） | `SnapFile`（`snapshot.rs:263-280`）约 104B（按字段估算）+名字堆分配（含 dev/ino/nlink/flags）；`SnapDir`（`snapshot.rs:245-261`）含完整 `path: String`；`DiskNode`（`disk.rs:299-320`）含完整 path/name String + 分类数组；SQLite 行更宽 | 调整 | 结构体字节数按字段静态计算；需 `@sizeOf`/Rust 基准对照与 RSS 实测 |
| ncdu (N2) | 2.9.2 (1b3d0a6) | MIT | `src/model.zig:90`; `src/model.zig:109`; `src/model.zig:221`; `src/model.zig:275` | `Entry::name` / `Entry::alloc` / `Dir::fmtPath` / `Link::path` | 名字按 `Ext? + Dir/Link/File + name + NUL` 一次分配；不存完整路径；`fmtPath`/`path` 沿 `parent` 链拼路径；`name()` 返回以 NUL 结尾的切片 | 路径重建 O(depth)；`Dir`/`Link` 各带 8B `parent`；`Link` 还要 `next/prev` 16B 才能找同 inode 的其它链接；`File` 无 parent 指针 | `SnapDir.path` 存完整路径（每目录一次），`SnapFile.name` 存 basename；`DiskNode.path` 每节点完整路径；索引 `index_directories` 为 `parent_id+name BLOB`（`schema.rs:63-77`） | 调整 | 源码核对；对快照体积做 A/B（去掉 SnapDir.path 估算） |
| ncdu (N3) | 2.9.2 (1b3d0a6) | MIT | `src/model.zig:44`; `src/model.zig:196`; `src/model.zig:257`; `src/mem_sink.zig:103`; `src/mem_sink.zig:140` | `Ref` union / `Dir.sub` / `Link.parent` / `mem_sink.Dir::{getEntry,final}` | `Ref = extern union { ptr, ref }` 让内存树和 bin_reader 文件树共用同一套结构；`Dir.sub` 是子项单向链表头，子项用 `Entry.next` 串起来（新项头插）；扫描期用每目录 `entries: HashMap` 按名字复用旧节点、`final` 删除未再出现的项 | 链表遍历/排序 O(n)；目录内按名字查找依赖扫描期临时哈希表（`final` 后释放）；`File` 不存 parent | 索引表 `index_directory_entries(dir_id,name,kind,file_object_id,child_dir_id)`（`schema.rs:126-143`）+ 聚合表（`schema.rs:145-162`）；无 `Ref` 双形态 | 调整 | 源码核对；内存树/文件树共用节点类型值得参考，链表本身不采用 |
| ncdu (N4) | 2.9.2 (1b3d0a6) | MIT | `src/model.zig:199`; `src/mem_sink.zig:115`; `src/mem_sink.zig:140`; `src/bin_export.zig:377`; `src/bin_reader.zig:474` | `Dir` 聚合字段 / `mem_sink.Dir::{addStat,final}` / `bin_export.Dir::final` / `bin_reader.get` | 扫描/刷新时就维护 `size/blocks/items/shared_size/shared_blocks`；导出写 `cumasize/cumdsize/items/shrasize/shrdsize`；读取时目录记录直接带聚合，显示目录行不需要读子项 | 聚合是扫描时快照，刷新必须清空重扫（`mem_sink.zig:177-194`、`main.zig:594-604`）；无世代/版本 | `index_directory_aggregates`（`schema.rs:145-162`）含 `total_allocated/total_logical/file_count/dir_count/shared_bytes/unknown_bytes/newest_mtime_ns`；`derive_views` 仍一次物化整个 scope 的 `DiskScanSnapshot`/`ScanSnapshot` | 调整 | 源码核对；大目录树浏览可直接读目录聚合而不物化子树的方案需实测 |
| ncdu (N5) | 2.9.2 (1b3d0a6) | MIT | `src/bin_export.zig:20`; `src/bin_export.zig:22`; `src/bin_export.zig:194`; `src/bin_export.zig:442`; `src/bin_reader.zig:504` | `SIGNATURE` / `ItemKey` / `Thread::itemStart` / `bin_export.done` / `bin_reader.open` | 签名 `"\xbfncduEX1"`；节点是 CBOR 子集（indefinite map + 整数 key）：`type,name,prev,asize,dsize,dev,rderr,cumasize,cumdsize,shrasize,shrdsize,items,sub,ino,nlink,ext`；itemref=`(block_num<<24)\|offset`，同块 `prev` 用负偏移压缩（`:183-191`）；尾部索引块 + `root_itemref`；可选 extended 字段 | 无校验和，损坏基本 `die()`（`bin_reader.zig:65-69`）；格式无版本号除签名 `EX1`；itemref 的 24 位 offset 限制块有效寻址 <16MiB（CLI 上限 16000KiB，`main.zig:303-307`）；依赖自定义 CBOR 解析器 | 无等价格式：SQLite 索引是唯一持久真相源 + `DiskScanSnapshot`/`ScanSnapshot` 内存/序列化结构；`muxlayer-index` 无块文件/根引用 | 调整 | 源码核对；不直接采用 CBOR 子集，按 N5–N9 做 E1 实验 |
| ncdu (N6) | 2.9.2 (1b3d0a6) | MIT | `src/bin_export.zig:70`; `src/bin_export.zig:100`; `src/bin_export.zig:108`; `src/bin_export.zig:123`; `src/bin_export.zig:460` | `blockSize` / `compressZstd` / `Thread::createBlock` / `Thread::flush` / `setupOutput` | 每块 zstd 压缩（`ZSTD_compress`，级别 `config.complevel` 默认 4，`ncdu.1:215-216`）；块头 4B `(id:4\|len:28)` + 4B `block_num`，压缩体，4B 尾；块大小随块号 64K→128K→256K→512K→1M→2M（`blockSize`，`:70-80`），大文件每块最多 2MiB 压缩输入；文件偏移上限 `1<<40`，索引上限 `1<<28` | 解压必须整块进行（2MiB 级块对随机浏览不友好）；预设 block size 只需处理 `expected_len > buf.len` 极端长路径；无压缩率自适应 | SQLite 默认无 zstd 块压缩；索引 DB 体积由页/索引决定；无块级导出 | 调整 | 源码核对；E1 中对比不同块大小（64KiB vs 2MiB）对字节/文件与浏览延迟 |
| ncdu (N7) | 2.9.2 (1b3d0a6) | MIT | `src/bin_export.zig:60`; `src/bin_export.zig:136`; `src/bin_export.zig:442`; `src/bin_reader.zig:72`; `src/bin_reader.zig:488`; `src/bin_reader.zig:504` | `blockHeader` / `index` / `done` / `readBlock` / `getRoot` / `open` | 每个数据块写完后在索引追加 8B：`bigu64((file_off<<24)\|block_len)`；结束时去尾、追加 8B `root_itemref` 与 4B 索引尾头；`open` 从文件最后 4B 得索引长度并整段 pread；`getRoot` 取索引最后 8B；`readBlock` 按 `(off,len)` pread 压缩体、`ZSTD_getFrameContentSize` 校验 `<1<<24` 后解压 | 索引整表常驻内存（最坏 `1<<28` B）；`readBlock` 用线性扫描 8 项缓存；根必须在末尾 8B；无目录级偏移表，目录子项靠 itemref 链表随机找块 | SQLite 有 B-tree 定位页 + 页缓存；`active_generation` + `root_dir_id`（`schema.rs:54-62`）；无“末尾索引+根引用”的紧凑快照 | 调整 | 源码核对；E1 采用同构索引设计并测打开/浏览 I/O |
| ncdu (N8) | 2.9.2 (1b3d0a6) | MIT | `src/bin_reader.zig:44`; `src/bin_reader.zig:54`; `src/bin_reader.zig:72`; `src/bin_reader.zig:105`; `src/bin_export.zig:237` | `global.blocks[8]` / `Block` / `readBlock` / `Dir` TODO | 固定 8 个解压块槽位，`last` 计数做 LRU；命中更新计数；未命中释放最旧块并 pread 解压新块；解压输出上限 `<1<<24`（约 16MiB）；`Dir` 上 TODO 明确指出按深度优先写会让父目录子项分散到多块 | 缓存只有 8 块，块较大或目录子项跨多个块时浏览会导致重复解压；单线程全局缓存；无预取；块内没有目录级重排 | SQLite 页缓存（默认由 rusqlite/SQLite 管理），`derive_views` 全量流式读取后物化内存结构；无显式 LRU 解压缓存 | 采用 | 源码核对；E1 复用“固定槽位 LRU + 上限校验”并测量命中率 |
| ncdu (N9) | 2.9.2 (1b3d0a6) | MIT | `src/bin_export.zig:12`; `src/bin_export.zig:88`; `src/bin_export.zig:123`; `src/bin_export.zig:237`; `src/bin_export.zig:311`; `src/bin_export.zig:377` | `global` mutex / `Thread` 缓冲 / `Dir::{addStat,final}` | 每个扫描线程有独立编码缓冲与 `block_num`；缓冲满即压缩成块，在 `global.lock` 下把块追加到文件并在索引占位；目录对象自带锁，`final` 先锁父目录再合并；写到一半的块号/索引与 `prev/sub` itemref 让多线程输出可乱序；`done` 统一 flush 所有线程缓冲并写索引 | `global` 锁上做压缩后写文件（写放大串行）；输出顺序非确定（依赖调度）；`Dir::final` 持有目录+父锁时做 inode 合并可能阻塞；无错误恢复（写失败 `ui.die`） | `muxlayer-index` 写入为单连接事务式 staging generation（`writer.rs:1`、`writer.rs:249-308`），`derive_views` 单次流式读；无并发写文件 | 调整 | 源码核对；E1 可先单线程生成，后续只对块压缩并行 |
| ncdu (N10) | 2.9.2 (1b3d0a6) | MIT | `src/model.zig:199`; `src/model.zig:417`; `src/model.zig:477`; `src/browser.zig:261`; `src/bin_export.zig:333` | `Dir` 注释 / `inodes.setStats` / `browser.Row.size` / `bin_export.Dir.countLinks` | 目录 `size/blocks` 统计“硬链接只计一次”的物理占用；`shared_size/shared_blocks` 统计该目录仍有外部引用的硬链接占用；UI 可切 `S`（shared）/`U`（unique=size-shared）/off（`browser.zig:268-277`、`u` 键 `browser.zig:1053`）；bin 导出在 `final` 时按目录合并 inode 计数来判断 `nfound < nlink` | 语义是“目录外是否还有引用”，不等于精确可回收；祖先目录逐层重复统计 shared（按设计）；完全依赖 `nlink` 与扫描瞬间一致性；**无 APFS clone / 稀疏识别** | `accounting.rs` 有 `shared_bytes/unknown_bytes/estimated_reclaimable_bytes` 概念，并区分硬链接/clone；`DiskNode` 有 `hardlinked_bytes` 但无 per-dir unique/shared 展示字段 | 调整 | 源码核对；MuxLayer 已有更细口径，只需评估是否补 per-dir unique/共享展示 |
| ncdu (N11) | 2.9.2 (1b3d0a6) | MIT | `src/model.zig:154`; `src/model.zig:178`; `src/model.zig:284`; `src/model.zig:300`; `src/model.zig:417`; `src/model.zig:477`; `src/mem_sink.zig:177`; `src/delete.zig:148` | `Entry::zeroStats` / `Link::{addLink,removeLink}` / `inodes.setStats` / `addAllStats` | 硬链接以 `(dev,ino)` 为键的循环链表保存；`addLink` 加入 `map` 与 `uncounted`；刷新/删除前 `zeroStats` 递归 `removeLinks` 并把统计从所有祖先目录扣除，再扫描重建并 `addAllStats` 只重算 `uncounted` 集合；`nlink` 不一致时用“已见链接数”兜底（`:441-445`）；旧 JSON `nlink=0` 时不标 shared | `removeLink` 注释明确不在删除单个链接时更新其他链接的 `nlink`，只有刷新再次遇到同 inode 才更新（`model.zig:307-313`）；刷新重扫子树而非增量；`nlink` 不一致只能近似；无 clone | MuxLayer 每次扫描/增量刷新从 inventory 重新生成对象表，不保留可变 `Link` 链表；`accounting.rs` 用 `occurrences` 与 `nlink/nlink_known` 计算，不依赖刷新时修补 nlink | 拒绝 | 源码对比核对；MuxLayer 的“从源数据重算”不会产生陈旧 nlink |
| ncdu (N12) | 2.9.2 (1b3d0a6) | MIT | `src/browser.zig:136`; `src/browser.zig:184`; `src/browser.zig:197`; `src/browser.zig:216`; `src/browser.zig:957`; `src/browser.zig:977`; `src/main.zig:457` | `loadDir` / `initRoot` / `enterSub` / `enterParent` / `bin_reader.get` | 读取 binfmt 时（检验签名后 `config.binreader=true`）只解 `root_itemref` 的根目录记录；`loadDir` 沿 `dir_parent.sub` 链表把当前目录子项逐条 `bin_reader.get` 到每目录 arena（`dir_alloc.reset(.free_all)`），并记录 `dir_refs` 以便进入子目录；进入/返回只按 `sub`/父栈的 itemref 重新加载当前目录；目录记录已带聚合所以列表直接显示大小/条目数 | 每次进目录需读 N 条子项记录 + 可能多次块解压；排序需全部子项；从文件读时刷新/删除/硬链接信息不可用（`browser.zig:957-979`、`browser.zig:478`）；单线程 | `derive_views` 一次物化 `DiskScanSnapshot`（`DiskNode` 树）与 `ScanSnapshot`；UI 视图基于 `DiskScanSnapshot`/SQLite 查询；`MAX_NODES=1,000,000` 截断 UI 树但共享快照/统计继续 | 调整 | 源码核对；按需加载概念可用于 E1/大目录树浏览，但需保留 SQLite 为真相源 |
| ncdu (N13) | 2.9.2 (1b3d0a6) | MIT | `src/scan.zig:99`; `src/scan.zig:191`; `src/scan.zig:271`; `src/scan.zig:297`; `src/sink.zig:68`; `src/sink.zig:160` | `State` / `Thread::scanOne` / `scan` / `sink.Dir::{addDir,unref}` | 线程池从固定 16 槽 LIFO 队列领取目录，线程本地栈深度优先扫描；子目录优先压入共享队列（满则压本地栈）；`Dir` 引用计数保证父目录在所有子目录 `final` 后才 `unref`/合并；`statAt` 用 `fstatat`（跟随/不跟随符号链接），按 `same_fs` 标 `.otherfs`、Linux `isKernfs` 标 `.kernfs`、`CACHEDIR.TAG` 标 `.pattern` | 默认 1 线程；无 macOS/Windows 原生批量枚举（逐项 `fstatat`）；队列固定 16；线程 0 兼做 UI 事件循环（`scan.zig:280`）；读取错误只置 `suberr`/`.err` 标记；多线程仅 mem/bin sink 支持（JSON 多线程会先退化为内存树，`sink.zig:232-237`） | MuxLayer `inventory.rs` macOS `getattrlistbulk` / Windows `FileIdExtdDirectoryInfo` + 有界 worker；`disk.rs` 同时有 mount/package/cloud/权限分类 | 拒绝 | 源码核对；不采用 Posix 逐项 `fstatat` 与固定 16 队列 |
| ncdu (N14) | 2.9.2 (1b3d0a6) | MIT | `src/json_export.zig:12`; `src/json_export.zig:64`; `src/json_import.zig:531`; `src/sink.zig:232`; `ncdu.1:96` | `json_export.Writer` / `ZstdWriter` / `json_import.import` / `sink.createThreads` | JSON 导出必须单线程深度优先；可选 zstd 流式压缩；多线程扫描时先整棵建内存树再导出；JSON 导入使用自写解析器（含 zstd 检测） | 文档给出 10k 文件约 600–700KiB 未压缩（`ncdu.1:96-106`），随文件数线性增长；导入解析器自研；无随机访问；MuxLayer 不需要该格式 | MuxLayer 无 JSON 全树导出；SQLite/派生快照已结构化 | 拒绝 | 源码核对；不引入 |

---

## 针对性问题回答

### 1. 2.x 内存布局与每文件字节成本

结构体（`src/model.zig`，全部 `align(1)` / 外部结构体）：

| 类型 | 字段布局 | 字节数（静态计算） | 说明 |
| --- | --- | --- | --- |
| `Entry`（所有节点前缀，`:65-74`） | `pack: Packed(u64)` + `size: u64` + `next: Ref(u64)` | 24 B | `pack` 打包 `etype(i3)+isext(1)+blocks(u60)`；`next` 在内存模式是指针，在 binreader 是 itemref |
| `File`（`:324-327`） | `Entry` + `name: [0]u8` | 24 + len(name) + 1 B | 普通文件（含非目录特殊项） |
| `Dir`（`:193-252`） | `Entry` + `sub: Ref` + `parent: ?*Dir` + `shared_blocks: u64` + `shared_size: u64` + `items: u32` + `pack(u32: dev u30+err+suberr)` + `name` | 64 + len(name) + 1 B | 前缀 24 + 8+8+8+8+4+4 = 64 B |
| `Link`（`:255-321`） | `Entry` + `parent` + `next` + `prev` + `ino: u64` + `pack(u32: counted+nlink u31)` + `name` | 60 + len(name) + 1 B | 仅 `nlink>1`（或非普通但 nlink>1）时使用；链表节点指回同 inode 其它链接 |
| `Ext`（`:329-347`） | `pack u8` + `mtime u64` + `uid u32` + `gid u32` + `mode u16` | 19 B | `--extended` 时额外前置；文档称约 +30% 内存（`ncdu.1:123-128`） |

分配方式（`src/mem_sink.zig:15-18`、`src/model.zig:109-127`）：
- 每线程一个 `ArenaAllocator`（底层 `page_allocator`）；每个节点一次 `allocWithOptions(u8, size, alignment=1)`，把 `Ext?+T+name+NUL` 连续放入；条目在进程退出前不释放。
- 扫描期每个目录还有一个 `entries: HashMap(*Entry, void)`（`mem_sink.zig:38-96`）用于按名字复用旧节点，只在 `final`（`:140-174`）前存在；硬链接另有全局 `model.inodes.map/uncounted`（`model.zig:374-411`），每个唯一 inode 若干指针+链表节点。
- 还有一个按块缓存的全局 `devices.list`（`u32` id，`model.zig:352-370`）与 `Dir.pack.dev: u30`。

结论（仅计模型本体，不含 allocator 对齐与扫描期哈希表）：
- 每普通文件 ≈ **25 + 名字字节数**（非 extended；例如 20 字节名字 ≈ 45 B）；extended 再加 19 B。
- 每目录 ≈ **65 + 名字字节数**（extended 再加 19 B）。
- 每硬链接额外比 `File` 多 36 B（Link 60 vs File 24），再加全局 inode 表槽位。
- 对比：MuxLayer `SnapFile`（`snapshot.rs:263-280`）字段 = `dir u32 + name String(24) + size/allocated/mtime_ms/mtime_nsec/ctime_ms(8×5) + dev/ino/ino_hi(24) + nlink u32 + flags u32`，约 104 B（静态估算，含对齐）+ 名字堆分配；`SnapDir` 另有完整路径 `String`。两者字段语义不同（MuxLayer 需要身份/时间/标志），不能只按字节比较。

### 2. 变长记录、目录/文件关系

- **变长**体现在两处：(a) 内存节点按 `Ext? + 类型结构 + 名字 + NUL` 一次分配（`model.zig:109-127`）；(b) bin 导出节点是 CBOR 不定长 map，字段按需省略（如文件没有 `items/cumdsize`，目录没有 `ino/nlink`，`shared` 为 0 省略，见 `bin_export.zig:276-330`、`:377-430`）。
- **关系**：目录通过 `Dir.sub` 指向子项链表头，每个子项通过 `Entry.next` 指向下一个兄弟（头插，`mem_sink.zig:103-106`）；子目录有 `parent: *Dir`，普通文件没有 parent；硬链接 `Link` 有 `parent` 且同 inode 的 Link 通过循环 `next/prev` 串起来。导出的 `prev` 字段保存子项链；`sub` 字段保存目录的子链头（`bin_export.zig:207`、`:427`）。
- **是否存完整路径**：**不存**。内存只有每个节点的 basename；`Dir::fmtPath`（`model.zig:221-238`）与 `Link::path`（`:275-281`）按 parent 链拼；browser 维护一个增量 `dir_path`（`browser.zig:211-214`）；binreader 也只保存根 itemref，当前路径由进入/返回时增删组件得出。唯一“完整路径”是根目录的 `name`（即用户传入的扫描路径）。

### 3. 二进制导出格式（binfmt）

写入（`src/bin_export.zig`）：
1. 文件头 8 字节签名 `"\xbfncduEX1"`（`:20`、`setupOutput :460-467`），`file_off = 8`；在 `global.index` 预留 4 字节索引头占位（`:467`）。
2. 每个线程一个 `Thread`（`:88-93`）：`buf` 初始 `blockSize(0)=64KiB`，`off` 初始为整块以触发首写 `flush`；`itemref` 为当前正在编码项的引用。
3. 节点编码（`:194-209`、`:183-191`）：CBOR 不定长 map 开头（`0xBF`）；key 用 `ItemKey` 枚举小整数（`:22-48`）；`type` 为 EType（负数特殊项），`name` 为字节串，`prev`/`sub` 为 itemref；`itemRef` 在引用指向同一块时改为负偏移（`itemref - r - 1`）以利压缩；结尾 `0xFF`。
4. 字段：文件写 `asize/dsize`（`dsize` 为 512B 块换算后的字节），硬链接类 `link` 额外写 `ino/nlink` 并登记每目录 `inodes`；目录 `final` 时写 `asize/dsize`、跨设备时 `dev`、`rderr`、`cumasize/cumdsize`、非零 `shrasize/shrdsize`、`items`、`sub`（只写非空子链）；extended 时加 `uid/gid/mode/mtime`（`:211-229`）。
5. 压缩块（`:108-121`）：块体 = `[4B id/len][4B block_num][zstd 压缩数据][4B footer]`；`blockHeader(id:4, len:28)`；`block_num` 大端 u32；`len` 为块总长；压缩调用 `ZSTD_compress(..., config.complevel)`，默认级别 4。
6. 追加块（`:123-149`）：全局锁内把 `(file_off << 24) | block_len` 写入 `index[4 + block_num*8 ..]`，`file_off += block_len`，随后 `writeAll`；然后分配下一块号并向 index 追加 8 字节占位；按 `blockSize(block_num)` 调整缓冲（64K→128K→256K→512K→1M→2M，`:70-80`）。
7. 收尾（`:442-458`）：各线程 `flush(0)`；去掉尾部多余 8B 占位；向 index 追加 8B `root_itemref`，追加 4B `blockHeader(1, index_len+4)`，再回填 index 开头 4B `blockHeader(1, index_len)`；把整个 index 写到文件末尾。读取端 `open`（`bin_reader.zig:504-521`）从文件最后 4B 读索引 block header，校验 id=1 且低 3 位为 0，算出索引长度并 `pread` 到内存；`getRoot`（`:488-490`）取 index 最后 8B。

### 4. 压缩块、块索引、根引用、子目录随机访问、有界解压缓存、并行写

- **块索引/随机访问**：索引是独立块（id=1）位于文件尾；每个数据块 8B 索引项。`readItem(ref)`（`bin_reader.zig:354-360`）校验 `ref < 1<<(24+32)`，块号 `ref>>24`，块内偏移 `ref & 0xffffff`，调用 `readBlock` 取解压后的块切片并解析。`readBlock`（`:72-112`）先查 `global.blocks[8]` 线性 LRU，未命中时查 index 得 `(off,len)`，`pread` `off+8..len-12` 的压缩数据，`ZSTD_getFrameContentSize` 必须 `0<rawlen<1<<24`，再 `ZSTD_decompress` 并放入槽位（淘汰最旧 `last` 的块并释放）。
- **子目录随机访问**：根目录由 `root_itemref` 解码（`browser.initRoot` `:184-195`）；`loadDir`（`:136-181`）从 `dir_parent.sub` 出发，沿每个子项的 `next` 逐条 `bin_reader.get` 解码（每项一次 `readItem`）；若子项是目录，记录 `dir_refs` 映射到其 itemref；进入子目录时 `enterSub`（`:197-214`）用该 ref 重新解码子目录记录；父目录栈保存 `dir_parents` 的 `model.Ref`（`:18`）。注意：**父目录记录本身只提供聚合与 `sub` 头指针**，子目录内容不会预先读。
- **有界缓存**：8 个解压块（`global.blocks: [8]Block`，`bin_reader.zig:44`），每块最多约 16MiB（校验 `<1<<24`），典型块 64KiB–2MiB。无预取。
- **并行写**：多线程扫描时，每个线程用自己的 `bin_export.Thread` 缓冲编码（`bin_export.zig:88-149`），块压缩可在锁外完成，追加文件与索引更新在 `global.lock` 内串行（`:128-140`）；每个 `Dir` 有自己的锁（`:247`），`final` 先锁父目录（`:377-392`）合并统计与 inode 后写自己的记录；由于使用 itemref 而非顺序索引，输出顺序可以乱序。
- **局限（源码明示/可推导）**：`bin_export.zig:238-242` TODO 指出深度优先写会把一个父目录的子项分散到多个块，重读该目录列表会变慢；文件损坏无校验路径，直接 `die()`；`readBlock` 每次未命中最多分配/解压约 16MiB；索引全量常驻内存。

### 5. 目录累计空间、unique 与 shared space、硬链接变化

- **累计空间**：内存中每个 `Dir` 的 `entry.pack.blocks/entry.size` 是该目录“去重后的物理占用”（注释 `model.zig:199-205`）；`items` 是该目录子树条目数。扫描时父目录 `addStat` 累加自身项（`mem_sink.zig:115-130`），子目录在 `final` 把“自己的总值 − 自己直接项”增量加到父目录的 `blocks/bytes/items`（`:140-174`），并向上传递 `suberr` 和最大 mtime。
- **unique / shared**：`shared_blocks/shared_size` 表示该目录中“仍然有指向目录外引用”的硬链接占用；删除该目录能回收的空间约等于 `size - shared_size`。实现：`inodes.setStats(l, add)`（`model.zig:417-471`）对同一 `(dev,ino)` 的所有 Link 节点，统计每个 `Dir` 上出现的次数；若某个祖先目录里出现的次数 < 有效 `nlink`，则将该硬链接字节同时加到 `shared_*`；否则只加普通 `size/blocks`。UI 用 `S/U/off` 三态显示（`browser.zig:261-279`、`:1053`；信息页 `browser.zig:511-517` 附近）。
- 二进制导出时 `countLinks`（`bin_export.zig:333-375`）在每个目录汇总 `inodes` map：全部链接都落在该目录子树内则把字节上交给父目录合并，否则把剩余 inode 合并进父目录，并在本目录记录 `shared = nfound < nlink`；`final` 把 `d.size + d.stat.size` 作为 `cumasize` 写入（`:397-424`）。`rderr` 根据 `d.err/d.suberr` 写 true/false。
- **硬链接变化**：`Link` 以循环链表保存同 inode 的所有链接（`addLink` `:284-297`）；`zeroStats`（`:178-188`）在刷新/删除前把子树统计清零并 `removeLinks` 从祖先目录扣除；`removeLink`（`:300-320`）在最后一个链接时删除 map 项，否则更新链表头并重新加入 `uncounted`；`addAllStats`（`:477-500`）只遍历 `uncounted`（若集合过大则退回全量遍历 `uncounted_full`）。注释明确：删除一个链接时不会去改其它链接记录的 `nlink`，只有刷新再次遇到同 inode 才可能更新（`:307-313`）；`nlink` 不一致时用已见链接数兜底（`:441-445`）；旧 JSON 导入 `nlink=0` 时不计 shared（`bin_export.zig:326-332`、`bin_export.zig:340-343`）。刷新通过 `mem_sink.createRoot` 先 `zeroStats`（`mem_sink.zig:177-194`），随后 `scan.scan` 重新遍历当前目录（`main.zig:594-604`）并在 `done` 调 `addAllStats`（`mem_sink.zig:196-212`）。

### 6. 按需浏览大树：要读多少记录？

- 读取 binfmt（`-f` 导入，签名匹配即 `config.binreader=true`，`main.zig:457-461`）：初始化只读索引 + 1 条根目录记录（`initRoot`）。打开某目录：**1 次父目录记录解码（已缓存）+ N 次子项记录解码**（N=该目录直接子项数），另加每个子项 `get` 内可能触发的块读取/解压（同一块只解压一次，受 8 块 LRU 限制）。进入子目录时重新解码该子目录记录（1 条，带其聚合与 `sub`），不读孙项。
- 目录的 `size/blocks/items/shared` 来自目录记录中的 `cumasize/cumdsize/items/shrasize/shrdsize`，所以**列表显示的目录大小/条目数/共享量不依赖子树**。
- 排序（`sortLt`，`browser.zig:84-118`）需要当前目录所有子项；隐藏过滤在 `loadDir` 中做（`:158-171`）。
- 内存上界：当前目录的子项模型（arena，每次 `loadDir` 重置）+ 8 个解压块 + 全局索引；从文件读取时刷新/删除/硬链接信息被禁用（`browser.zig:957-965`、`:977-979`、`:478`）。

### 7. 与 MuxLayer 增量事务索引的契合度

- **ncdu 没有增量索引**：刷新或删除后是“zeroStats + 重扫当前目录 + 重算硬链接”，没有 mtime/ctime 变更检测、没有 WAL/世代、没有并发读者写事务模型；`model.zig` 的 `Link` 可变链表与 `nlink` 陈旧问题在增量场景更明显。
- **MuxLayer 的真相源是 SQLite 事务索引**：`index_directories`、`index_file_objects`、`index_directory_entries`、`index_directory_aggregates`、`index_generations`（`schema.rs:15-29`、`:43-77`、`:86-162`），由 `writer.rs` 以 staging generation 原子发布（`writer.rs:1`、`:332`、`:1048`），`derive_views` 在单个 SQLite 读事务里一次流式扫描生成 `DiskScanSnapshot` + `ScanSnapshot`（`derive.rs:150-200`）。
- **契合方式（不替换索引）**：ncdu 的“目录聚簇块 + 目录聚合 + 根引用 + 8 块 LRU”可以作为 **SQLite 世代发布后的派生只读快照（可选、可重建、非真相源）**：目录聚合与完整路径/身份信息来自 SQLite；块布局参考 ncdu，但把子项按 `dir_id` 连续写入，避免 ncdu 的 TODO 问题；保留校验和与版本号；增量刷新仍走 SQLite 脏目录/世代发布，派生快照要么按变更目录重写受影响的块（需 COW/空闲列表，成本更高），要么按需重建。若只是 UI 浏览，SQLite 查询 + `index_directory_aggregates` 已经能提供目录聚合，“是否值得额外一份派生快照”必须由实验决定。

### 8. 紧凑存储实验提案（E1：目录聚簇只读快照，PDC）

**目的**：验证“借鉴 ncdu 的紧凑块格式”在 MuxLayer 真实/合成数据上是否比现有 SQLite 索引在**字节/文件、冷开、单目录浏览读块数、峰值内存**上显著更优；不改变 SQLite 作为唯一事务真相源。

**输入与基线**
- 数据：A) MuxLayer 现有 `muxlayer-index` 对一个真实 scope（建议 ≥500k 文件、≥50k 目录）完整构建后的 DB；B) 合成树（固定随机种子；1M 文件 / 100k 目录，含 1000 个 1000+ 子项的宽目录、硬链接 1%、10% 深目录），便于可复现。
- 基线指标（全部实测，不能估算）：
  1. `bytes_per_file_sqlite = (page_count * page_size + WAL 当前大小) / live_files`；用 `dbstat`/`sqlite3` 量 `index_directory_entries`、`index_file_objects`、`index_directory_aggregates` 及各自索引占用。
  2. `derive_views` 冷/热耗时与峰值 RSS（现有代码 `derive.rs:150`）。
  3. 浏览一个 10k/50k 子项目录：SQLite 查询耗时、页读取数（`sqlite3_stmt_status`/`EXPLAIN QUERY PLAN`）、首屏延迟。
  4. 冷打开 + 读根目录：从进程启动到首个目录列表可用的时间。

**实验原型（独立 branch/benchmark，不进入生产默认路径）**
- 文件布局沿用 ncdu 思路但按目录聚簇：
  - 头：magic + version + scope fingerprint + generation + `zstd` 参数 + 统计计数；
  - 目录表：每条目录记录含 `parent_ref`、名字、聚合（allocated/logical/files/dirs/shared/unknown）、`children_ref`；
  - 子项存储：**同一目录的全部子项在一个生成缓冲区里连续编码**（varint kind/flags/名字长度/名字/allocated 增量或原值/logical/共享标记/文件对象 id），编码满 `block_bytes`（测 64KiB 与 2MiB 两档）才切块；大目录横跨连续多个块并在目录记录里记录起始块+条目数（或块列表），保证“一个目录 = 连续块区间”；
  - 块体 zstd（level 3 与 6 两档），块头/索引与 ncdu 同构：每块 8B 索引 `(offset<<24)|len`、尾部索引块、8B root_ref；
  - 读取端实现 8 块 LRU 解压缓存（复用 N8 语义），按 `children_ref` 直接顺序读连续块解出 N 条子项，无需链表跳转。
- 正确性校验：对同一 scope 生成 PDC 后全量遍历，与 `derive_views` 的 `DiskScanSnapshot` 逐节点比较（名字、kind、allocated/logical、聚合、shared/unknown 标志）；随机抽样 1000 个目录比较列表。

**预期可度量的对照（假设，待实测校准）**
| 指标 | SQLite 基线（待测） | PDC 目标/预期 | 判定阈值（需先量基线后固定） |
| --- | --- | --- | --- |
| 字节/活跃文件 | 由 DB 实测（预计随索引数与行宽显著高于纯记录，但未测不得引用数值） | 记录本体约 25–45 B + 名字 + 压缩（按 ncdu 比例估算，未测） | PDC ≤ 0.5× SQLite 且重建/导出耗时可接受才立项；若 >0.8× 则放弃 |
| 浏览 10k 子项目录需解压块数 | SQLite 页数实测 | 按目录聚簇：ceiling(记录总长 / 64KiB)，典型 ≤3 块；最坏全目录跨块 | 中位数 ≤2 块、P95 ≤ 记录体积/64KiB+2 块 |
| 冷打开到根列表 | `derive_views` + 查询实测 | 读索引 + 根目录块（常数次 pread），预期远低于全量 `derive_views` | 若冷开 ≥ 现有直接查 SQLite 则无收益 |
| 峰值 RSS 浏览 50k 子项目录 | 现有视图实测 | ≤ 8×block_size 解压缓存 + 当前目录解码记录（如 64KiB 块 ≈ 0.5MiB 缓存） | 不高于 SQLite 方案 1.2× |
| 增量更新 | SQLite 世代/脏目录实测 | 若只重写受影响目录块：需 COW 索引与重写块；否则全量重建（可能慢于 SQLite 增量） | 仅当“按目录重写”成本 ≤ SQLite 增量 2× 才考虑常驻维护，否则只做导出/静态浏览 |

**可落地的最小实验（先做，成本低）**：E2 — 不新建文件格式，只验证“目录聚簇”收益：用 `sqlite3` 对同一份索引执行 `SELECT ... FROM index_directory_entries WHERE dir_id=? ORDER BY name` 并统计 `dbstat` 页与耗时；再与“把目录子项按 dir_id 连续写入一个 zstd 块文件”的原型对比同一目录浏览。若 E2 显示 SQLite 已能在 1–2 页内满足浏览，则 E1 整体降级为“仅导出场景”。

---

## 对 MuxLayer 的决策汇总

1. **采用**：8 块有界解压 LRU + 解压输出上限校验（`bin_reader.zig:44`、`:105`）作为紧凑快照读取器的基础约束。
2. **调整**：目录级预计算聚合 + 根引用访问（`N4/N7`）用于“大目录树浏览不物化全量树”的派生视图；SQLite 仍为唯一真相源，不从 ncdu 引入 `Link` 可变链表与刷新时修补 nlink 的做法。
3. **调整**：按 E1/E2 实验决定是否落地“目录聚簇块快照”；在实验前不做生产实现。
4. **拒绝**：ncdu 的 POSIX-only `fstatat` 扫描（N13）、单线程 JSON 导出（N14）、以及硬链接刷新时的 nlink 修补模型（N11）。

## 未验证与限制

- 本报告为源码级研究，**未运行 ncdu 或任何基准**；所有字节数均为按字段宽度的静态计算（Zig 结构体未实际 `@sizeOf` 验证），所有性能/体积“预期/目标”为实验假设，不是测量结果。
- 未实测 zstd 默认压缩级别下 binfmt 的真实压缩比，也未测量 8 块 LRU 在随机宽目录上的命中率。
- 未审计 `libzstd` 与 `ncurses` 的许可证文本，仅确认仓库自身为 MIT。
