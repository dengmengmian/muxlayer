# 02 · dua-cli 源码研究报告（Batch A Final v2）

## 结论摘要

1. **不推荐整库替换 MuxLayer 遍历引擎**。dua 由 `src/`（CLI + 交互 + 聚合/快照/对比）和 `crates/dua-lib`（`dua-core` 工作窃取遍历库）组成；其核心能力 MuxLayer 已在 `inventory.rs`、`disk.rs`、`snapshot.rs`、`accounting.rs` 中具备更完整的部分，且 `dua-core` 自述 API 不稳定（`crates/dua-lib/src/lib.rs:3`）。
2. **值得借鉴但需调整的点**：(a) macOS `SF_FIRMLINK` 条目绕开 bulk 属性、用路径 `symlink_metadata` 暴露真实目标（`macos/mod.rs:586-593`）——MuxLayer 已用 `visited_dirs`/`dir_seen` 去重别名，但未见 `SF_FIRMLINK` 特定元数据回填，需实测后再决定是否补齐；(b) 快照格式自带 SHA-256 校验、可预分配、逐条有界解码、跨平台路径字节编码（`snapshot/mod.rs:310-437`）；(c) 两快照“流式归并 diff”，内存只与树深/路径长度相关（`diff.rs:257-434`）；(d) 按目录批次聚合 `AncestorUpdates`/`PartialAggregate` 降低热路径写放大。
3. **应拒绝的点**：APFS clone 处理把 `EF_MAY_SHARE_BLOCKS` + `clone_id` 当作“整个 data fork 可去重”，重复 clone 只计 `allocated - data_allocated`（资源分支），会低估部分共享块；MuxLayer 现有 `EF_SHARES_ALL_BLOCKS && clone_ref_count>1` 才去重、其余计入 `unknown/shared` 的保守口径更诚实。
4. Windows 文件身份 dua 只用 `FILE_ID_BOTH_DIR_INFO.FileId` 64 位 + 卷序列号；MuxLayer 已用 `FileIdExtdDirectoryInfo` 128 位并有 `FileIdBoth` 回退，且对 `nlink` 不可用如实标记 `nlink_known=false`，dua 无此区分。
5. 内存树方面 dua 的 48 字节定长 `TreeNode` + 名字字节 arena + 32 位索引 + free-list 复用，比 MuxLayer `DiskNode`（每节点完整 `path`/`name` String）紧凑得多，但缺少 inode/field 级等信息；适合作为“大内存树/只读快照”的 **实验性** 参考，而非直接替换。
6. **许可**：MIT（`LICENSE:1-3`、`Cargo.toml:9`）。

---

## 元信息与许可

| 项目 | 值 | 证据 |
| --- | --- | --- |
| 仓库 | `Byron/dua-cli` | `/private/tmp/muxlayer-r9-a3-src/dua-cli` |
| 提交 | `7d6341390da970f56225d659dbfbe1be66598f10` | `git rev-parse HEAD` |
| 版本 | `dua-cli 3.2.0`，内嵌 `dua-core 7.1.0` | `Cargo.toml`（workspace package version）、`crates/dua-lib/Cargo.toml:3` |
| 主许可 | MIT（Copyright (c) 2019 Sebastian Thiel） | `LICENSE:1-3`、`Cargo.toml:9`、`crates/dua-lib/Cargo.toml:9`（workspace 继承）、`crates/dua-trash/Cargo.toml:8` |
| 主要依赖 | `crossbeam`、`gix`（zlib/hash）、`windows-sys`、`libc`、`inferno` 等 | `Cargo.toml`、`crates/dua-lib/Cargo.toml`；仓库未附第三方许可目录 |
| 文档/约束 | 只读扫描、不跟随符号链接；交互清理与删除在 `src/interactive/`、`src/clean.rs` | `crates/dua-lib/src/lib.rs:25-26`、`README.md` |

---

## 对比表（项目：dua-cli）

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| dua-cli (D1) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `crates/dua-lib/src/macos/mod.rs:433`; `crates/dua-lib/src/macos/attributes.rs:113`; `crates/dua-lib/src/macos/attributes.rs:167` | `ReadDir::refill` / `requested_attributes` / `ParsedRecord::data_fork` | `getattrlistbulk` + `FSOPT_PACK_INVAL_ATTRS`；请求完整 FTS 属性（含 ctime/uid/gid/mode/flags）；可选取 `ATTR_FILE_DATAALLOCSIZE`、`ATTR_CMNEXT_CLONEID/EXT_FLAGS`；仅列目录权限不足时降级为 `LIST_ONLY_ATTRIBUTES` 回退 | clone 字段仅在 `extended_attributes` 开启时请求，且按 `EF_MAY_SHARE_BLOCKS` 过滤；每条目录需重试受限属性；无 dataless 标记 | `inventory/macos.rs:127` 起的 `getattrlistbulk` 枚举，请求 clone_id/ext_flags/clone_ref_count（`inventory/macos.rs:22-27`、`381-398`），并区分权限错误 | 调整 | 源码核对；可对照 MuxLayer 属性掩码确认未漏字段 |
| dua-cli (D2) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `crates/dua-lib/src/macos/mod.rs:543`; `crates/dua-lib/src/macos/mod.rs:586`; `crates/dua-lib/src/macos/attributes.rs:21` | `ReadDir::next_record` | 若记录 `flags & SF_FIRMLINK != 0` 或属性不满足 FTS stat 合约，则改用 `symlink_metadata(parent/name)` 获取可见目标元数据（dev/ino/size/nlink） | 每个 firmlink 额外一次路径 `lstat`；需请求 `ATTR_CMN_FLAGS`；注释说明 XNU bulk 查找带 NOCROSSMOUNT | MuxLayer 未见 `SF_FIRMLINK` 元数据回填，但有别名去重：`inventory.rs:227`/`:292` 的 `dir_seen` 与 `disk.rs:906-928` 的 `visited_dirs` 按 `(dev,ino,root)` 避免 firmlink/bind mount 重复下降与重复记账；若 bulk 对 firmlink 返回占位元数据仍有偏差 | 调整 | 需 macOS 实测：对 `/Users`、`/Applications` 等 firmlink 比较 bulk 属性 vs `stat`（dev/ino/size），有偏差才补 `SF_FIRMLINK` 回填 |
| dua-cli (D3) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `crates/dua-lib/src/windows.rs:252`; `crates/dua-lib/src/windows.rs:284`; `crates/dua-lib/src/windows.rs:324`; `crates/dua-lib/src/windows.rs:346`; `crates/dua-lib/src/windows.rs:374`; `crates/dua-lib/src/windows.rs:448` | `Metadata` / `hard_link_id` / `ReadDir::{open,refill,entry_at}` | 每目录一个 handle，`GetFileInformationByHandleEx(FileIdBothDirectoryInfo)` 取一批记录；`GetFileInformationByHandle` 取卷序列号；每条取 `EndOfFile/AllocationSize/LastWriteTime/FileId`；`hard_link_id=(volume_serial,file_id)`；`FileId==0` 视为无身份 | 仅 64 位 `FileId`，不用 `FileIdExtdDirectoryInfo`/128 位身份（ReFS 128-bit file id 场景受限）；无 `nlink`，硬链接去重只按“首次出现”；无 dataless/recall 属性字段（仅 unstable 的 `FileAttributes`） | MuxLayer `inventory/windows.rs` 使用 `FileIdExtdDirectoryInfo`（128 位，失败回退 `FileIdBoth`，`windows.rs:1-4`、`35-36`、`371-397`），`FileIdInfo` 128 位路径身份（`571-603`），真实 allocation、reparse/cloud 分类、`nlink_known=false`（`windows.rs:86-113`） | 拒绝 | 源码对比核对；MuxLayer 口径更强，不引入 dua 的 64 位限制 |
| dua-cli (D4) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `crates/dua-lib/src/lib.rs:1`; `crates/dua-lib/src/lib.rs:195`; `crates/dua-lib/src/lib.rs:1281`; `crates/dua-lib/src/lib.rs:1375`; `crates/dua-lib/src/lib.rs:1484`; `crates/dua-lib/src/lib.rs:1580` | `Order` / `worker_loop` / `run_job` / `read_dir_parallel` / `read_dir_native` | 工作窃取池（crossbeam Injector + 每 worker deque）；Linux 目录枚举后把元数据按小块拆成 stealable `Job::Stat`；macOS/Windows 走原生 `read_dir_native`；两种产出顺序 `ParentFirst`/`Completion`；每 worker 结果队列容量 `queued_batches_per_worker` 默认 2；Linux completion 模式每批最多 512 条合并 | 调度/事件较复杂；线程与队列参数需要调；`dua-core` API 不稳定；无持久状态/增量 | `inventory.rs` 原生枚举 + 有界 worker；`disk.rs` 单次构建 `DiskScanSnapshot`；`writer.rs` 批量写 SQLite | 拒绝 | 源码核对；不替换遍历引擎 |
| dua-cli (D5) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/traverse.rs:61`; `src/traverse.rs:81`; `src/traverse.rs:149`; `src/traverse.rs:309`; `src/traverse.rs:957`; `src/traverse.rs:1005`; `src/traverse.rs:1336`; `src/traverse.rs:1596`; `src/traverse.rs:1762` | `TreeNode` / `EntryData` / `Tree` / `TraversalEvent` / `AncestorUpdates` / `BackgroundTraversal::{start_inner,integrate_traversal_event}` | `BackgroundTraversal` 在独立线程运行 `visit_from_paths`，把 `EntryBatch` 经 bounded(4) channel 发给消费者；`integrate_entry` 在 arena 里建节点，`AncestorUpdates` 缓存同父批次字节/条目数后沿祖先链一次累加；`TraversalEvent` 也承载 RootError/Finished/CandidateStarted | 事件流依赖“父先于子”不变量，违反会 panic；消费者必须持续排空否则 worker 阻塞；clean 候选需 staging 状态机 | `scan_disk_scope` 单线程构建 + progress 回调；索引侧 `ingest_batch`（`writer.rs:903`）；无独立事件线程 | 拒绝 | 源码核对；MuxLayer 当前单次快照+分批落库已满足 |
| dua-cli (D6) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/traverse.rs:61`; `src/traverse.rs:149`; `src/traverse.rs:309`; `src/traverse.rs:352`; `src/traverse.rs:784` | `TreeNode` / `Tree::{try_reserve_exact,try_append_name}` | 节点 48 字节（`size u64, mtime i64, entry_count u64, name_start u32, name_len u32, parent/first_child/next_sibling u32, flags u32`）；名字进共享 `Vec<u8>`；32 位槽位索引；`flags` 打包占用/目录/IO 错/entry_count/宽数据；移除槽位 free-list 复用；越界 size/mtime 进 `wide: HashMap` | 无文件身份/inode/cktime；mtime 超出 i64 ns（约 1677–2262）进 side map；名字只追加不压缩（删除不回收 name 字节）；全部 API 自研、无持久化 | `DiskNode`（`disk.rs:299-320`）含完整 `path`/`name` String、`categories[12]`、`children Vec`、`removed`；`SnapDir/SnapFile` 含 dev/ino/nlink/flags | 调整 | 估算 + 建议基准：大目录树 RSS 对比（48B+name vs DiskNode） |
| dua-cli (D7) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/aggregate.rs:113`; `src/aggregate.rs:168`; `src/aggregate.rs:206`; `src/aggregate.rs:248`; `src/aggregate.rs:514` | `entry_contribution` / `PartialAggregate` / `ParallelAggregate::{add_batch,finish_root}` / `aggregate_inner` | 每个 worker 在 visitor 回调里把本批贡献累加进 `PartialAggregate`（按 root 存 `Mutex<HashMap>`）；128 个 `InodeFilter` 分片按 `(dev,ino)` 散列（APFS clone 模式强制 1 片）；contributor 位图标记根- worker 关系；根 `Finished` 后合并 partial 并输出；无需建树 | 仅聚合总量/错误/最小最大；树形输出必须另建 `Traversal`；根内多个 worker 的 partial 最终要合并；`count_hard_links` 时绕过去重 | `disk.rs` 在遍历时按目录聚合到 `DiskNode`；`accounting.rs` 用全局对象名表；`derive_views` 一次流式扫描 SQLite 生成树与快照 | 调整 | 源码核对；若 worker 聚合锁竞争成为瓶颈，可借鉴“按 `(dev,ino)` 分片 + 批合并”，需先测量 |
| dua-cli (D8) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/inodefilter.rs:9`; `src/inodefilter.rs:17`; `src/inodefilter.rs:58`; `src/inodefilter.rs:77`; `src/inodefilter.rs:109`; `src/inodefilter.rs:156`; `src/traverse.rs:1543`; `src/traverse.rs:1795` | `InodeFilter::{hard_link_identity,add,add_dev_inode,add_directory}` / `commit_clean_inodes` | Unix `nlink>1` 或 macOS 目录返回 `(dev,ino)`；`add_dev_inode` 记录剩余 `nlink-1`，前 `nlink` 次观测计入、之后移除表项；macOS 目录因 bulk 少报 `nlink` 先用 `UNRESOLVED_DIRECTORY_LINKS`，第二次遇到才 `symlink_metadata` 求真实 nlink；Windows 用 `hard_link_id`；clean 候选的共享 inode 影响延迟到候选被接受时提交 | 依赖扫描瞬间的 `nlink`，若外部还有未扫描链接则“共享”信息只能由上层按 `nlink` 推断；macOS 目录特例增加一次路径查询；clean staging 维护成本 | MuxLayer `accounting.rs` 以对象 `occurrences` 与 `nlink/nlink_known` 判断 `shared/reclaimable`，Windows 目录枚举 `nlink_known=false` 不伪造；`inventory` 对 macOS 目录仅用文件 nlink 做文件去重 | 拒绝 | 源码对比核对；MuxLayer 对未知 nlink 更保守 |
| dua-cli (D9) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/inodefilter.rs:178`; `src/inodefilter.rs:184`; `src/inodefilter.rs:197`; `src/inodefilter.rs:203`; `src/aggregate.rs:222`; `src/traverse.rs:2278`; `crates/dua-lib/src/macos/attributes.rs:167` | `ApfsFilter::add_clone` / `InodeFilter::allocated_size` / `size_on_disk` | 同一 `(dev,ino)` 只注册一次 `(dev,clone_id)`；clone 流未见过→计入 `allocated_size`，已见过→只计 `allocated_size - data_allocated_size`（资源分支部分）；`clone_id` 仅当 `EF_MAY_SHARE_BLOCKS` 且拿到 `ATTR_FILE_DATAALLOCSIZE` 时存在；APFS clone 模式把 inode 分片降为 1 | 把“可能共享”当成“整个 data fork 共享”：`EF_SHARES_ALL_BLOCKS`、`clone_ref_count` 未校验，部分 clone 共享块会被少计；clone 组必须有 1 个文件完整计入、其余仅资源分支；只支持 macOS 且需显式开启 clone 元数据 | MuxLayer `inventory.rs:133-140` 仅在 `EF_SHARES_ALL_BLOCKS && clone_ref_count>1` 视为全共享；`accounting.rs:370-385` 将 `EF_MAY_SHARE_BLOCKS` 但非全共享计入 `unknown/shared`；`fileops_unix.rs:645-668` 删除时检查两类标志 | 拒绝 | 源码对比核对；采用 dua 口径会破坏 MuxLayer 的 `unknown` 诚实性 |
| dua-cli (D10) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/snapshot/mod.rs:13`; `src/snapshot/mod.rs:294`; `src/snapshot/mod.rs:310`; `src/snapshot/mod.rs:369`; `src/snapshot/mod.rs:440`; `src/snapshot/mod.rs:728` | `write` / `write_raw` / `read` / `parse_record` / `Replay` | 导出：`DUASNAP\0` + version(u16) + PATH_ENCODING + u64 node_count/name_bytes → 先序记录：ULEB128 parent_distance、flags、ULEB128 name_len+原生字节、ULEB128 size(u128)、zigzag 秒+纳秒、可选 entry_count；子项按名字排序保证确定性；footer 0+node_count；尾部 SHA-256；可选 zlib。导入：`Replay::new` 先流式校验 SHA-256，再 seek 回去逐条有界解码 | 平台路径编码打标（Unix 字节 / Windows UTF-16LE）导致跨平台不可互读；无随机访问索引；`Replay` 需 `Read+Seek`；无 inode/allocated/hardlink/clone 信息；只是树/大小/mtime 快照 | SQLite 索引（含 128-bit 身份、nlink、clone、allocated/logical、dataless、flags、世代）+ 内存 `ScanSnapshot`；无同类带校验和的便携快照格式 | 调整 | 源码核对；若导出/跨机迁移需要，可借鉴 SHA-256 校验、长度上限、确定性排序、平台路径编码，但字段应映射 MuxLayer 语义 |
| dua-cli (D11) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/diff.rs:257`; `src/diff.rs:368`; `src/diff.rs:133`; `src/diff.rs:154`; `src/diff.rs:218` | `diff_snapshots` / `walk_changes` / `Cursor::{advance,skip_to_prefix,advance_past_current}` | 两个 `Replay` 游标做归并连接，键为 `(root ordinal, path components + sibling ordinal)`；只在一边出现的目录用 `advance_past_current` 整棵跳过；`prefix` 过滤；变化先流式输出，摘要交给单独线程收集并按 `summary_limit` 截断；内存 O(树深 × 名字长度) | 依赖名字+同级序号键：重命名=删除+新增，根顺序变化会放大差异；只比 `size/is_dir`（无 mtime、inode、共享/克隆标记）；需两次可 seek 快照并各自先跑一遍校验和 | MuxLayer 有世代/作用域/脏目录与子树刷新差值（`disk.rs:1824` `apply_delta`），未发现通用“两次扫描对比”功能 | 调整 | 建议实验/单测：基于两次 `derive_views` 结果验证流式 diff 的键语义；不建议替换现有增量索引 |
| dua-cli (D12) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `crates/dua-lib/src/lib.rs:728`; `src/traverse.rs:1107`; `src/traverse.rs:1494`; `src/traverse.rs:1596`; `src/traverse.rs:1162`; `src/traverse.rs:1543` | `Walk::next_cancellable` / `CancelOnDrop` / `BackgroundTraversal::{start_clean,integrate_traversal_event}` | 取消：`AtomicBool` 100ms 轮询，取消后丢弃缓冲、停止并 join worker；`CancelOnDrop` 在后台遍历被 drop 时置位；错误：每条 `metadata` 可为 `io::Error` 并转为 `metadata_io_error` 标志；root 级 `RootError`/worker `WorkerFailed` 作为事件/错误返回；clean 候选在暂存根中扫描，任何错误/取消使 `stage.valid=false`，仅完整有效候选提交并结算 inode/clone 贡献 | 取消需等在途文件系统调用返回；节点错误只有布尔的 `metadata_io_error` 无分类；事件不变量破坏会 panic；clean 暂存增加状态复杂度 | MuxLayer `cancel` 回调贯穿遍历、`coverage.partial_reason`、`DiskErrorCounts` 分类与样本（`disk.rs:324-341`）、`snapshot` 计划/应用两阶段 | 拒绝 | 源码核对；MuxLayer 的取消/错误分类已覆盖，不引入 dua 的事件状态机 |
| dua-cli (D13) | 3.2.0 / dua-core 7.1.0 (7d63413) | MIT | `src/inodefilter.rs:17`; `src/inodefilter.rs:42`; `src/aggregate.rs:248`; `src/aggregate.rs:514`; `src/traverse.rs:2278` | `InodeFilter::needs_tracking` / `ParallelAggregate::add_batch` | 只需追踪的条目（硬链接或 macOS clone）才进分片锁；普通文件走无锁本地 `InodeFilter`；按批处理完后统一更新 worker 的 partial | 仍有两级锁（分片 + worker map）；clone 模式下退化为单一全局分片；`needs_tracking` 每次条目判断 | MuxLayer `accounting.rs` 单线程 `UnifiedAccountingSink` 聚合；`inventory` worker 只产生条目 | 调整 | 源码核对；批量收集后单线程归并已是 MuxLayer 模式，无需借鉴锁分片 |

---

## 针对性问题回答

### 1. 原生枚举

- **macOS**：`crates/dua-lib/src/macos/mod.rs`。`ReadDir::refill`（`:433`）调用 `getattrlistbulk`（`:451`），`FSOPT_PACK_INVAL_ATTRS`（`:438-442` 附近）并在开启 APFS clone 元数据时附加 `FSOPT_ATTR_CMN_EXTENDED`（`:444`）。属性集在 `crates/dua-lib/src/macos/attributes.rs:29-57`：
  - `FTS_COMMON_ATTRIBUTES`：RETURNED_ATTRS、NAME、DEVID、OBJTYPE、CRTIME/MODTIME/CHGTIME/ACCTIME、OWNERID/GRPID/ACCESSMASK/FLAGS、FILEID；
  - `FTS_FILE_ATTRIBUTES`：LINKCOUNT、ALLOCSIZE、IOBLOCKSIZE、DEVTYPE、DATALENGTH；
  - 可选 APFS：`ATTR_FILE_DATAALLOCSIZE`、`ATTR_CMNEXT_CLONEID/EXT_FLAGS`；
  - `LIST_ONLY_ATTRIBUTES`（`:45-49`）用于目录只读权限不足时降级。
  - `SF_FIRMLINK` 条目回退路径 `symlink_metadata`（`macos/mod.rs:586-593`）；MuxLayer 侧对应机制是遍历级 `dir_seen`/`visited_dirs` 别名去重（`inventory.rs:227`、`:292`，`disk.rs:906-928`），不做 `SF_FIRMLINK` 条件回填。`Metadata::from_std`（`macos/mod.rs:176-203`）把 `blocks()*512` 当总分配，data fork 分配单独保存，只有 `clone_id` 合法时才带有。
- **Windows**：`crates/dua-lib/src/windows.rs`。`ReadDir::open`（`:324`）打开目录句柄并用 `GetFileInformationByHandle` 取卷序列号（`:331-342`）；`refill`（`:346-373`）用 `GetFileInformationByHandleEx(FileIdBothDirectoryInfo)` 填充 64KiB 缓冲（`DIRECTORY_BUFFER_WORDS = 8*1024`，`:29`）；`entry_at`（`:374-470`）逐记录解析 `EndOfFile/AllocationSize/LastWriteTime/FileId`，`FileId==0` 视为无身份（`:448-449`）；`hard_link_id` 返回 `(volume_serial, file_id)`（`:284-286`）。显式根路径的 `from_path` 走 `BY_HANDLE_FILE_INFORMATION`（`:97`）。
- **Linux/其他**：`read_dir` 后把每项元数据拆成 `Job::Stat` 小批次由多 worker 并行 `stat`（`crates/dua-lib/src/lib.rs:1484`、`:1705`）。

### 2. 并行遍历

- 工作窃取池：crossbeam `Injector` + 每 worker `Worker` deque；任务分 `Job::{StartRoot,ReadDir,Stat,CloseInput}`（`crates/dua-lib/src/lib.rs:425` 起）；`run_job`（`:1375`）分发；`worker_loop`（`:1281`）窃取/停车；结果按 `Order::{ParentFirst,Completion}` 合并或直接发（`:195`、`:1373-1483`）。
- 多根流式接入：`MultiWalkBuilder::stream_roots`（`:880`）；新根优先于旧树，避免饿死。
- 与 MuxLayer：MuxLayer 采用有界 worker + 原生枚举，不引入 dua 的 job/scheduler 复杂度即可满足需求。

### 3. 后台遍历与事件传递

- `BackgroundTraversal::start_inner`（`src/traverse.rs:1336`）：启动 `dua-fs-walk-dispatcher` 线程，`visit_from_paths` 的 visitor 把 worker 批次包成 `TraversalEvent::EntryBatch { entries, root_path, device_id, root_idx }`（`:1407`）发送到 `crossbeam::channel::bounded(4)`（`:1352`）；消费者通过公共 `event_rx: Receiver<TraversalEvent>` 接收。
- `TraversalEvent`（`:957-1003`）还定义 `DiscoveryProgress`、`CandidateStarted/Finished`、单个 `Entry(Result<TraversalEntry, Error>, Arc<PathBuf>, u64, usize)`、`RootError`、`Finished`、`Batch`。
- 消费端 `integrate_traversal_event`（`:1596`）→ `integrate_entries`（`:1726`）→ `integrate_entry`（`:1762`）；同批兄弟项用 `AncestorUpdates`（`:1005-1049`）累计 bytes/entries，先沿父链一次性 `flush`，避免每个文件都走一遍祖先链。
- 错误作为事件/结果值传递：条目级错误进入 `integrate_entry` 计 `io_errors` 并在根上记错；worker 失败发 `RootError`/`WorkerFailed`；`Finished` 汇总 `total_bytes`。

### 4. 树 / arena 存储

- `Tree`（`src/traverse.rs:309-321`）：`nodes: Vec<TreeNode>`、`names: Vec<u8>`、`free_head: u32`、`len`、`wide: Option<HashMap<TreeIndex, WideData>>`。
- `TreeNode`（`:149-161`，注释 `:61-73` 明示 64 位平台 48 字节）：`size u64, mtime i64, entry_count u64, name_start u32, name_len u32, parent u32, first_child u32, next_sibling u32, flags u32`；`flags`（`:22-27`）打包占用/目录/metadata_io_error/entry_count/wide size/wide mtime。
- `EntryData`（`:81-93`）：`size: u128`、`mtime: SystemTime`、`entry_count: Option<u64>`、`metadata_io_error: bool`、`is_dir: bool`；对外提供 `entry()` 按需组装。
- 名字只存一次于 `names` 字节 arena（`try_append_name` `:784`）；树用 32 位槽位索引（`TreeIndex(NonZeroU32)` `:31`）；删除后槽位经 `next_sibling` 组成 free-list 复用（`:743-783`）；`path_of` 沿 parent 重建（`:613-624`）。
- 限制：无 per-node inode/nlink/allocated 字段；名字 arena 只追加不回收；`size` > 64 位或 mtime 超出 `i64` ns 范围进入 `wide` 哈希表（`wide_data` `:728`）。

### 5. 聚合

- `aggregate.rs`：`entry_contribution`（`:113-166`）把一条记录转为 size/errors/is_file：先 `InodeFilter.add` 做硬链接/克隆去重，再按 `crossdev::is_same_device` 判卷，再按 apparent/allocated 取值（macOS 分配路径经 `inodes.allocated_size` 处理 clone）。
- `PartialAggregate`（`:168-203`）：`bytes u128, errors, entries, smallest, largest, is_file`；`ParallelAggregate`（`:206-...`）：每 worker 一个 `Mutex<HashMap<root_idx, PartialAggregate>>`、`contributors` 位图、128 个 inode 分片（`INODE_SHARDS` `:216`；APFS clone 场景降为 1 片 `:221-229`）。
- `aggregate_inner`（`:514`）：`visit_from_paths` 的 visitor 回调直接 `add_batch`（`:248-296`）；主线程 `walk.recv` 等 `RootEvent::Finished` 后 `finish_root` 合并；未要求排序时，完成连续前缀的根立即输出；`total` 最后输出。
- 树形 `dua tree` 走 `BackgroundTraversal` + `Traversal`，不用于纯总量聚合。

### 6. APFS clone

- 仅 macOS 且 `Options.apfs_clone_metadata=true` 时收集：`requested_attributes` 请求 `ATTR_FILE_DATAALLOCSIZE` 与 `ATTR_CMNEXT_CLONEID/EXT_FLAGS`（`attributes.rs:55-57`、`:113-131`）；`ParsedRecord::data_fork`（`:167-178`）仅当 `EF_MAY_SHARE_BLOCKS` 时保留 `clone_id`。
- 记账：`InodeFilter::allocated_size`（`src/inodefilter.rs:184-193`）→ `ApfsFilter::add_clone`（`:203-219`）：
  - `allocated_size == 0` → 全计 0，直接 `true`；
  - 无 clone_id → 计全量；
  - 同一 `(dev,ino)` 第二次见（硬链接/重叠根）→ 计全量（与硬链接去重配合）；
  - 新 inode 首次出现 → 记录到 `streams`，计全量；
  - clone_id 已出现 → 返回 `false`，调用方只计 `allocated_size - data_allocated_size`（即资源分支/元数据部分）。
- 状态共享：`ParallelAggregate` 在 clone 模式下把所有条目打到 1 个 inode 分片（`aggregate.rs:221-229`）；`Traversal` 模式用单个 `InodeFilter`；`clean` 候选暂存时先记录 `deferred_inodes`，接受时 `commit_clean_inodes`（`traverse.rs:1543`）。
- 限制（源码事实）：未使用 `ATTR_CMNEXT_CLONE_REFCNT`，未区分 `EF_SHARES_ALL_BLOCKS` 与 `EF_MAY_SHARE_BLOCKS`，因此 **部分共享** 文件也会被当作整个 data fork 可去重；对于 clone 只有部分块共享的场景会低估。另 clone 过滤只统计 data fork，资源分支永远单独计入（`allocated_size - data_allocated_size`），与 MuxLayer 的“全共享=EF_SHARES_ALL_BLOCKS && refcount>1；否则可能部分共享→unknown”相比更激进。

### 7. 硬链接与 Windows 文件身份

- Unix：`InodeFilter::hard_link_identity`（`inodefilter.rs:17-39`）要求 `nlink>1`，macOS 目录例外；`add`（`:58-75`）把文件交给 `add_dev_inode`（`:156-175`）。语义：首次见到记录 `nlink-1` 并计入；后续每次减 1 且不计入；减到 1 时移除表项，之后的条目重新计一次——用于处理“多个根/重叠扫描”中同一 inode 的多次出现。
- macOS 目录：`add_dev_inode` 前先 `add_directory`（`:109-149`），用 `UNRESOLVED_DIRECTORY_LINKS = u64::MAX` 占位；若因为另一个根再次遇到同一目录，才 `symlink_metadata` 求真实 `nlink` 并调整计数。注释说明 bulk 的 `ATTR_DIR_LINKCOUNT` 不含 `.`/`..`。
- Windows：`Metadata.hard_link_id()`（`windows.rs:284-286`）返回 `(volume_serial, file_id)`；`InodeFilter::add` Windows 分支（`inodefilter.rs:77-87`）用 `HashSet` 首次去重；`file_id` 为 0 时返回 `None` 表示无法识别。**只有 64 位 FileId**，没有 ReFS 128 位扩展；也没有目录硬链接/卷内 mount point 的特殊处理。
- MuxLayer 对比：`inventory/windows.rs` 已使用 128 位 `FileIdExtdDirectoryInfo`（失败回退 64 位）与 `FileIdInfo` 路径查询，并在枚举记录中保留 `nlink_known=false`，`accounting.rs` 会对不可知 nlink 标 `estimated`/`shared`，不比 dua 差。

### 8. 快照导入导出

- 写：`src/snapshot/mod.rs:294-307` `write`（可选 zlib，`gix::zlib::stream::deflate::Write`）；`write_raw`（`:310-437`）：
  - 头：`MAGIC=b"DUASNAP\0"`、`version=2`、`PATH_ENCODING`（Unix=0 / Windows=1，`:21-26`）、u64 `stored_node_count`、u64 `stored_name_bytes`（先遍历一遍统计，供读取端预分配）；
  - 每条记录（先序、根按输入顺序、子项按名字+索引排序保证确定性）：ULEB128 `parent_distance = node_id - parent_id`、`flags`（目录/metadata_io_error/entry_count）、ULEB128 `name_len` + 原生名字字节、ULEB128 `size`（u128）、zigzag 秒 + 纳秒、可选 ULEB128 `entry_count`；
  - 末尾：`0` 分隔 + ULEB128 `node_count`，随后 32 字节 SHA-256（`gix::hash::io::Write` 全程哈希）。
  - 读取端 `read`（`:440-484`）先校验再构建 `Traversal`，用头部的 node/name 计数 `try_reserve_exact`；`Replay::new`（`:253-289`）先流式 `verify_checksum`，之后每次 `next_entry` 只解码一条记录（单条名字 ≤1MiB、记录 ≤2MiB，`:17-18`）。

### 9. 流式对比

- `diff_snapshots`（`src/diff.rs:257`）创建两个 `Replay` 并在独立线程收集摘要，主线程调用 `walk_changes`（`:368`）。
- `Cursor`（`:27-36`）维护 `key: Vec<KeyPart>`（名字字节 + `sibling_ordinal`）、当前路径栈、深度；`advance_raw` 从流中读一条并更新路径/键；`cmp_key` 做字典序比较；`advance_past_current` 对整棵目录跳过子树；`skip_to_prefix` 按 `--prefix` 跳。
- 结果：Added/Removed/Modified；`directories_only` 只报目录聚合变化；折叠深度内用 `CollapsedChange` 汇总净增减；内存只随深度和当前路径名增长，不物化整棵树。
- 限制：快照本身只带 `size/is_dir/mtime/entry_count`，所以 diff 不感知硬链接/克隆/权限等；根顺序变化会误报。

### 10. 取消与错误传播

- `Walk::next_cancellable`（`crates/dua-lib/src/lib.rs:728-793`）：每 100ms 轮询 `AtomicBool`，取消时清空缓冲、停止并 join worker，返回 `None`；再调用会被拒绝（注释 `:733-735`）。
- `BackgroundTraversal` 持有 `_cancelled: Option<CancelOnDrop>`（`traverse.rs:1077-1096`），drop 时置位（`:1107-1115`）；后台线程收到取消后停止发批并发送 `Finished`（若发送失败只记日志）。
- 错误：`TraversalEvent::Entry(Err(...))` 与 `RootError`；`integrate_entry` 将错误计入 `stats.io_errors` 并 `record_error_on_root`（`:1494-1528`）；元数据错误使 `EntryData.metadata_io_error=true`；worker 级失败经 `RootEvent::WorkerFailed`/`Event::WorkerFailed` 上抛。
- clean 专用路径：`start_clean_inner`（`:1189`）与 `walk_clean_candidates`（`:2029`）；候选先建 `staging_root`，任何错误/取消令 `stage.valid=false`；只有 `CandidateFinished(accepted=true)` 才 detach 并挂到遍历根、提交 inode/clone 贡献（`:1632-1648`、`1543`）。

### 11. 与 MuxLayer 现状对比与决策

| dua 机制 | MuxLayer 现状 | 决策 |
| --- | --- | --- |
| dua-core 工作窃取遍历器 | `inventory.rs` 原生枚举 + 有界 worker，`disk.rs`/`snapshot.rs` 已覆盖 macOS/Windows | 拒绝整库替换 |
| macOS `SF_FIRMLINK` 路径重查 | 已有遍历级 `(dev,ino)` 别名去重（`inventory.rs:227/292`、`disk.rs:906-928`），未见 `SF_FIRMLINK` 条件回填 | 调整（先做 macOS 实测，仅当 bulk 元数据偏差才补） |
| APFS 激进整 data-fork 去重 | `accounting.rs` 只对 `EF_SHARES_ALL_BLOCKS && refcount>1` 去重，其余未知 | 拒绝 |
| Windows 64 位 FileId | MuxLayer 已用 128 位 FileId + 回退 | 拒绝 |
| 48B `TreeNode` + name arena | `DiskNode` 每节点完整路径/名字，内存更重 | 调整（实验） |
| 快照 SHA-256 + 有界记录 + 固定路径编码 | SQLite 索引 + 内存快照 | 调整（若新增导出格式） |
| 两快照流式 diff | 仅子树刷新 delta，无通用两代 diff | 调整（历史对比场景） |
| 事件批 + AncestorUpdates | 单线程构建 + SQLite 批写 | 拒绝 |
| 取消/错误布尔位 | `cancel` 回调 + `DiskErrorCounts` + `coverage.partial_reason` | 拒绝 |

---

## 未验证与限制

- 只读源码，未运行 `dua` 或其测试；关于 clone 低估、firmlink 行为、内存节省均为源码推导，需实验验证。
- 未核对 `gix`/`windows-sys` 等第三方许可文本（仓库未附第三方许可目录），仅确认本仓库声明 MIT。
- `src/clean.rs`、`src/interactive/`、`src/stacks.rs`、`crates/dua-trash` 只做了目录级浏览，未展开审计（与本次问题无直接关系）。
