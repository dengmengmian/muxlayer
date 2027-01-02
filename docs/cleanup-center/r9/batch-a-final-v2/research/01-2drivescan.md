# 01 · 2drivescan 源码研究报告（Batch A Final v2）

## 结论摘要

1. **没有“中间树结果”**：`scan-core` 先把整棵目录树构建成临时 `DirTmp` 树，扫描结束后 `flatten` 成 arena `Tree`，一次性通过 `scan-done` 发给 UI；扫描期间只有 90ms 节流的计数/当前路径 `scan-progress` 事件。取消时只把部分树写盘，不展示。
2. **增量重扫仅凭目录 mtime**：未变化目录直接复用，条件包含 `mtime == 上次` 且早于 `scanned_at - 2s`，只对子目录做一次 `lstat`、对 ≥16MiB 的文件重新 `stat`。原地增长的小文件、旧文件的 mtime、复用目录里的硬链接 inode 都不会刷新，存在陈旧计数与硬链接重复计数风险。
3. **内存树为扁平 arena**：`Vec<Node>` + `u32 NodeId`，每个节点存相对名字（不存完整路径），但每个名字是独立 `Box<str>` 堆分配，目录另有 `Box<[u64;8]>` 分类数组；没有 2drivescan 侧节点上限。
4. **持久化为顺序 LZ4 格式（`.2ds`）**：头部明文摘要可单独列出；主体 LZ4 流按先序存储增量式 varint 记录；加载时顺序解压并自底向上重算汇总。无块索引、无随机访问、无校验和。
5. **Windows 口径明显弱于 macOS**：Windows 使用 `std::fs::read_dir + md.len()`，按逻辑长度而非分配块计数，无硬链接/文件身份，无语义卷边界；macOS 使用 `getattrlistbulk` 且不请求 APFS clone / data-fork 分配字段。
6. **Collector 只做“祖先覆盖”去重**，不做物理重叠（硬链接别名 / APFS clone）分析；硬链接只在扫描时把后遇到的别名 `size` 置 0，删除别名时 `freed` 为 0。
7. **许可**：主仓库与 `crates/scan-core`、`src-tauri`、`website`、`ui` 声明均为 MIT；未在仓库内发现第三方依赖的独立许可归档，复用代码前需另行核对依赖许可。

---

## 元信息与许可

| 项目 | 值 | 证据 |
| --- | --- | --- |
| 仓库 | `joostiphone/2drivescan` | `/private/tmp/muxlayer-r9-a3-src/2drivescan` |
| 提交 | `7ec73183114978cbe88bb08e7de41d52605f1d09` | `git rev-parse HEAD` |
| 版本 | 0.6.0（`scan-core` 与 `twodrivescan` 同步） | `crates/scan-core/Cargo.toml:3`、`src-tauri/Cargo.toml:3` |
| 主许可 | MIT（Copyright (c) 2026 2DriveScan contributors） | `LICENSE:1-3`、`README.md:134-136` |
| 子组件声明 | `scan-core`: MIT；Tauri app: MIT；`package.json`: MIT；website composer: MIT | `crates/scan-core/Cargo.toml:6`、`src-tauri/Cargo.toml:6`、`package.json:6`、`website/composer.json:11` |
| 第三方依赖 | 未随仓库提供独立第三方许可文件；未发现 vendored 第三方源码 | `find` 结果仅见根 `LICENSE`；依赖见 `crates/scan-core/Cargo.toml:12-16`、`src-tauri/Cargo.toml:21-33`（`lz4_flex`、`rayon`、`serde`、`xxhash-rust`、`tauri`、`sysinfo`、`trash` 等） |
| 清洁室声明 | 清理规则为 clean-room，基于厂商文档/常识 | `docs/cleanup-rules.md:1-10` |

> 说明：`website/` 是仓库内附带的 Laravel 网站，不是扫描核心；其 composer 依赖未在仓库内附许可文件。子组件“代码本身”为 MIT，但依赖许可本次仅做源码层确认，未运行许可证扫描器。

---

## 对比表（项目：2drivescan）

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 2drivescan (F1) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/scanner.rs:498`; `crates/scan-core/src/scanner.rs:435`; `src-tauri/src/main.rs:548`; `src-tauri/src/main.rs:569`; `src-tauri/src/main.rs:624` | `scan` / `flatten` / `run_scan` / 90ms ticker | 完整递归扫描到 `DirTmp`，结束时 `flatten` 进 `Tree` 并只发一次 `scan-done`；期间 90ms 发 `scan-progress` 计数 | 扫描中无任何可浏览的部分结果；首结果延迟=全量完成；取消只把部分树存盘并发 `scan-failed`（`main.rs:640-650`） | `scan_disk_scope` 是单次完整构建（`disk.rs:1250`）；有 progress 回调与 `ingest_batch` 分批写索引（`writer.rs:903`）；同样不提供部分树浏览 | 拒绝 | 源码核对；无运行时首结果延迟数据 |
| 2drivescan (F2) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/scanner.rs:478`; `crates/scan-core/src/scanner.rs:498`; `crates/scan-core/src/scanner.rs:400`; `crates/scan-core/src/scanner.rs:435` | `default_threads` / `scan` / `finish` | 每线程 16MiB 栈的 rayon 池，线程数 `cpus*2` 夹在 4..32；对子目录 `into_par_iter` 递归；先建成 `DirTmp` 再整体 flatten | 递归深度=目录深度；扫描期同时持有 `DirTmp` 与最终 `Node` 两份树；仅按目录检查取消（`scanner.rs:250`）；无节点数上限 | `inventory.rs` 原生枚举 + 有界 worker（`inventory.rs:1305`、`inventory.rs:934`）；`disk.rs` 限制 UI 节点 `MAX_NODES=1,000,000`（`disk.rs:54`）但遍历/统计继续 | 拒绝 | 源码核对 |
| 2drivescan (F3) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/tree.rs:30`; `crates/scan-core/src/tree.rs:227`; `crates/scan-core/src/scanner.rs:435`; `crates/scan-core/src/tree.rs:56` | `Node` / `Tree` / `flatten` | 扁平 `Vec<Node>`，`NodeId=u32`；节点存 `name: Box<str>`、`parent`、`children: Vec<NodeId>`、`mtime`、`size/items`；目录额外 `cats: Option<Box<[u64;8]>>` | 按字段对齐估算每节点约 88B（`Box<str>16 + size8 + items8 + (parent4+5个标志字节，对齐后占16) + mtime8 + Vec24 + cats8 = 88B`）之外，还有每节点名字堆分配、每目录 64B 分类数组、每目录 children Vec；无节点上限 | `DiskNode`（`disk.rs:299-320`）含完整 `path`/`name` String、`children: Vec<usize>`、`categories: [u64;12]`；`MAX_NODES` 仅用于 UI 物化节点（`disk.rs:54`） | 调整 | 估算；需 `size_of`/RSS 基准验证 |
| 2drivescan (F4) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/tree.rs:403`; `crates/scan-core/src/tree.rs:591`; `crates/scan-core/src/scanner.rs:174`; `crates/scan-core/src/scanner.rs:302` | `Tree::path_of` / `Pending` | 内存树只存相对 basename，`path_of` 沿 parent 链拼路径；`find_path` 逐级线性找子节点；扫描期 `Pending` 同时持有完整 `PathBuf` 与 name 的 `Box<str>` | 同名文件在不同目录各存一份名字（无 interning）；扫描期队列项重复路径；路径查询 O(depth)；`find_path` 对子节点线性扫描（`tree.rs:596-599`） | `SnapDir` 存完整 `path: String`，`SnapFile` 存 `dir: u32 + name`（`snapshot.rs:245-280`）；`DiskNode.path` 每节点完整字符串（`disk.rs:301`）；索引目录表为 `parent_id + name BLOB`（`schema.rs:63-77`） | 调整 | 源码核对；可对快照体积做 A/B |
| 2drivescan (F5) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/scanner.rs:34`; `crates/scan-core/src/scanner.rs:38`; `crates/scan-core/src/scanner.rs:226`; `crates/scan-core/src/scanner.rs:344`; `crates/scan-core/src/scanner.rs:519` | `Ctx::reusable` / `reuse_dir` / `MTIME_SLACK_NS` / `REMEASURE_FROM` | 目录 mtime 相同、目录完整未读错、mtime 早于 `scanned_at-2s` 才复用；复用目录对每个子目录 `stat`，对 ≥16MiB 文件重新 `stat`，其余文件沿用旧 size/mtime | 原地增长的小文件（<16MiB）不更新；旧文件 mtime 陈旧影响“按年龄筛选”；复用目录不重新登记硬链接 inode，跨目录硬链接可能重复计数；未来时间/时钟偏差使目录永不复用；exclusion 变化或旧版无 file dates 时全量失效（`scanner.rs:517-524`） | `snapshot.rs:1118` `plan_incremental_refresh` 用目录 `mtime_ms+mtime_nsec+ino` 判定变更，并且对未变更目录中的记录文件逐一 `symlink_metadata` 重测（`snapshot.rs:1411-1446`） | 拒绝 | 源码对比核对；建议补一条“未变目录内小文件原地增长”回归测试确认 MuxLayer 覆盖 |
| 2drivescan (F6) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/scanner.rs:188`; `crates/scan-core/src/scanner.rs:208`; `crates/scan-core/src/scanner.rs:316`; `crates/scan-core/src/tree.rs:717` | `Ctx::first_link` / `Ctx::inodes` / `Tree::remove` | Unix 上用 16 个 shard 的 `HashSet<(dev,ino)>`，`nlink<=1` 直接计入；并行遍历中先遇到的链接得 size，其余置 0；删除节点按节点 size 计算 freed | 谁带 size 由并行顺序决定；非 Unix（Windows）恒为 `true`，硬链接重复计数；复用目录不再登记 inode；删除被置 0 的别名 freed=0；不处理 APFS clone | 统一 inventory 提供 `dev/ino/nlink/nlink_known`；`accounting.rs` 以对象表按 `(dev,ino)` 去重并区分 `shared/unknown/reclaimable`；Windows 明确 `nlink_known=false` | 拒绝 | 源码核对 |
| 2drivescan (F7) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/store.rs:3`; `crates/scan-core/src/store.rs:29`; `crates/scan-core/src/store.rs:217`; `crates/scan-core/src/store.rs:322`; `crates/scan-core/src/store.rs:388` | `store::write` / `store::load` / `open_checked` | `"2DSCAN"`+u16 版本+u32 头长+明文头；随后 LZ4 frame，先序记录：kind/flags/category、varint name、目录存“自身 size=总 size-子项和”+zigzag mtime+child_count，文件存 size+mtime；加载时逆序自底向上重算 totals/cats；临时文件+rename 原子写 | 无块索引/随机访问，加载必须全程解压；无校验和；名字加载用 `String::from_utf8_lossy`（`store.rs:131-139`）可能静默替换非法字节；汇总与主体不一致时无校验；隐藏空间不存（重算） | SQLite WAL 索引 + 事务世代发布（`schema.rs:15-29`）；`DiskSnapshotMeta` 单独摘要；没有顺序压缩快照格式 | 拒绝 | 源码核对；格式兼容性测试见 `lib.rs:200-219`、`lib.rs:326-350` |
| 2drivescan (F8) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/tree.rs:627`; `crates/scan-core/src/tree.rs:156`; `crates/scan-core/src/tree.rs:182`; `src-tauri/src/main.rs:261`; `src-tauri/src/main.rs:28`; `src-tauri/src/main.rs:746` | `Tree::compare_with` / `Comparison` / `write_scan` / `load_comparison` | 按目录树逐层按名字匹配（≤16 子项线性、>16 用 HashMap），给出 size delta 与“新增”；每个根目录保留当前 `.2ds` 与上一份 `.prev`；最多保留 12 个保存扫描；比较时整棵加载 `.prev` | 重命名=删除+新增；仅保留一份历史；比较需整树加载与全量节点映射；隐藏空间不参与 delta；不比较 mtime/身份 | SQLite `index_generations`/`index_scopes`/`index_dirty_directories`（`schema.rs:43-61`、`schema.rs:174-182`）；`derive_views` 按活跃世代派生；未发现面向用户的两代扫描 diff（仅有子树刷新 delta `disk.rs:1824`） | 拒绝 | 源码核对；如需历史对比参考 02 报告流式 diff |
| 2drivescan (F9) | 0.6.0 (7ec7318) | MIT | `src-tauri/src/main.rs:298`; `crates/scan-core/src/tree.rs:340`; `crates/scan-core/src/tree.rs:25`; `src-tauri/src/volumes.rs:215`; `crates/scan-core/src/store.rs:12` | `add_hidden_space` / `Tree::add_hidden_space` / `Kind::Hidden` / `Plan::volume` | 仅当扫描根恰为卷挂载点时，`hidden = volume.used - tree.size`，超过 64MiB 且超过 used/200 才建合成 `Hidden` 子节点挂到根；不落盘，打开保存扫描时重算；比较时忽略 Hidden | 阈值会隐藏小差额；只对挂载点根生效；used 含快照/其他卷/不可读等，无法细分；excluded 目录空间被吞进 hidden；无“归属说明/证据” | 无合成 Hidden 节点；`ScanCoverage.unknown_unattributed_bytes` 只在 `scope_kind=="entireMac"` 以 `volume.used - total_allocated` 记录（`disk.rs:1542-1549`、`disk.rs:1599`） | 调整 | 源码核对；把 `unknown_unattributed_bytes` 做成可展示字段/分段并披露口径 |
| 2drivescan (F10) | 0.6.0 (7ec7318) | MIT | `src-tauri/src/volumes.rs:65`; `src-tauri/src/volumes.rs:250`; `src-tauri/src/volumes.rs:306`; `src-tauri/src/volumes.rs:354`; `crates/scan-core/src/scanner.rs:303` | `ignored_mount` / `options_for` / `Ctx::device_allowed` | Unix 用 `allowed_devices` 限制同卷；Linux 解析 `/proc/self/mounts` 排除嵌套挂载（同源 bind mount 除外）；macOS 根为 `/` 或 Data 时把 system+Data 两个 dev 视为同一卷，并在 `/` 时排除 `/System/Volumes` 等；Windows 不设规则，依赖不跟随重解析点 | Linux 依赖静态伪文件系统名单与运行时挂载表；非挂载点根的隐藏空间不计算；Windows 无卷边界规则且未处理挂载点目录 | `disk.rs` 有缓存挂载表与 `mount_points` 集合（`disk.rs:104`、`disk.rs:671`、`disk.rs:1025`），inventory 支持 `same_device` | 拒绝 | 源码核对；MuxLayer 已覆盖边界处理 |
| 2drivescan (F11) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/listing.rs:67`; `crates/scan-core/src/listing.rs:327`; `crates/scan-core/src/listing.rs:414`; `crates/scan-core/src/listing.rs:188`; `crates/scan-core/src/listing.rs:54` | `list_dir` / `list_dir_bulk` / `parse_fields` / `disk_size(windows)` | macOS：`getattrlistbulk`，256KiB 线程本地缓冲，请求 NAME/DEVID/OBJTYPE/MODTIME/FILEID + LINKCOUNT/ALLOCSIZE，遇错回退 `read_dir+lstat`；Windows：`read_dir` + `md.len()`，云属性返回 0；不请求 clone/ext-flags/data-fork 分配 | macOS 未请求 `ATTR_CMNEXT_CLONEID/EXT_FLAGS`、`ATTR_FILE_DATAALLOCSIZE`，无 clone 识别；Windows 用逻辑长度非分配块，无 `nlink/ino`，无硬链接身份；macOS 任何记录错误整目录回退 | `inventory/macos.rs` 请求 clone_id/ext_flags/clone_ref_count（`inventory/macos.rs:22-27`、`inventory/macos.rs:381-398`）；`inventory/windows.rs` 采用 `FileIdExtdDirectoryInfo` 128-bit id、真实 allocation、dataless/reparse 分类（`inventory/windows.rs:1-4`、`inventory/windows.rs:86-113`） | 拒绝 | 源码核对；MuxLayer 字段口径更完整 |
| 2drivescan (F12) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/listing.rs:44`; `crates/scan-core/src/listing.rs:54`; `crates/scan-core/src/listing.rs:221`; `crates/scan-core/src/listing.rs:286`; `src-tauri/src/main.rs:503` | `disable_cloud_downloads` / `setiopolicy_np` / `ListError::CloudOnly` | macOS 进程级 `IOPOL_MATERIALIZE_DATALESS_FILES_OFF`；列举 dataless 目录得 `EDEADLK`(11) 归为 `CloudOnly`，返回空且 `complete=false` 的目录；Windows 按 OFFLINE/RECALL 属性返回 size 0 | macOS 只在整目录列举失败时识别云端目录，单个 dataless 文件无标记；跳过目录未计数错误；Linux 无处理；进程级策略影响整个进程 | `inventory.rs:85-118` 有逐条 `dataless` 标志；`snapshot.rs:39-40` `FILE_DATALESS`；`disk.rs` 统计 `cloud_placeholders`；Windows 也逐条标记 | 拒绝 | 源码核对；拒绝进程级副作用式处理，保留逐条标记 |
| 2drivescan (F13) | 0.6.0 (7ec7318) | MIT | `src-tauri/src/main.rs:1024`; `src-tauri/src/main.rs:1038`; `src-tauri/src/main.rs:1104`; `crates/scan-core/src/duplicates.rs:136`; `crates/scan-core/src/duplicates.rs:269` | `covered_ids` / `resolve_items` / `trash_nodes` / `compare_files` / `identity` | Collector 只根据树祖先关系计算 `covered`，删除时跳过被祖先覆盖项、根与 Hidden；物理硬链接仅靠扫描时 size=0；重复文件排除硬链接身份仅 Unix；无 APFS clone | 收集项之间无物理重叠分析：硬链接别名/clone 同时收集时估算与去重失真；删除别名 freed=0；Windows 重复文件不排除硬链接；hash 为 XXH3-128 非加密哈希且不做字节复核 | `accounting.rs` 用文件对象表计算 `shared/unknown/reclaimable`；`fileops_unix.rs:645-668` `clone_sharing_of` 检查 `EF_SHARES_ALL_BLOCKS`/`EF_MAY_SHARE_BLOCKS` | 拒绝 | 源码核对；MuxLayer 口径更保守且区分 unknown |
| 2drivescan (F14) | 0.6.0 (7ec7318) | MIT | `crates/scan-core/src/duplicates.rs:1`; `crates/scan-core/src/duplicates.rs:105`; `crates/scan-core/src/duplicates.rs:116`; `crates/scan-core/src/duplicates.rs:136` | `find_duplicates` / `duplicate_candidates` / `compare_files` | 三轮过滤：同长度→首尾 16KiB XXH3-128→全文 XXH3-128；并行读取；取消返回部分结果；硬链接不视为副本 | 哈希碰撞不做字节比对；仅 Unix 排除硬链接；全文读取全部候选；没有跨卷保护；无增量（每次重算） | `muxlayer-cleanup/src/dupes.rs` 为现有重复文件模块（未在本报告改动） | 拒绝 | 源码核对 |

---

## 针对性问题回答

### 1. 首个真实结果何时发出？扫描期间是否有中间结果？

- **没有中间树结果**。`scan()`（`crates/scan-core/src/scanner.rs:498-554`）在 `pool.install` 内递归执行 `scan_dir`，所有 `DirTmp` 完成后才在 `flatten`（`scanner.rs:435-476`）里生成 `Tree` 并返回。
- Tauri 侧 `run_scan`（`src-tauri/src/main.rs:548`）在扫描线程启动 90ms 周期 ticker（`main.rs:568-597`），仅发送 `ProgressEvent`（`files/dirs/bytes/errors/reused/current/elapsed_ms`，`main.rs:76-88`）；UI `onProgress` 只更新进度条数字与当前路径（`ui/js/main.js:477-490`）。
- 扫描结束后才发 `scan-done`（`main.rs:624`），把整棵 `Tree` 放进 `AppState`。开始扫描时先 `set_tree(&state, None)` 清空旧树（`main.rs:530-540` 附近）。
- 取消时走 `Ok(partial)` 分支（`main.rs:640-650`）：把不完整树保存到磁盘并发送 `scan-failed { cancelled: true }`，**不会**展示部分结果；下一次扫描可从该部分树继续。

### 2. 百万级文件如何存储？如何避免重复路径存储？

- **内存**：`Tree { root_path, nodes: Vec<Node>, ... }`（`tree.rs:227-243`），`NodeId = u32`（`tree.rs:15`）。`Node`（`tree.rs:30-57`）保存 `Box<str> name`、`size/items` 累计值、`parent`、`children: Vec<NodeId>`（按 size 降序）、`mtime`、`kind/category/3 bool`、目录 `cats: Option<Box<[u64;8]>>`。
- 估算每节点约 88 字节（布局估算，未编译验证），加上每节点独立名称堆分配、每目录 64B 分类数组与 children Vec 容量，以及 `DirTmp` 在扫描期的另一份临时树（`scanner.rs:129-148`）。因此峰值内存明显高于“单份紧凑数组”。
- **避免完整路径**：节点只存 basename；`path_of` 沿 `parent` 向上拼（`tree.rs:403-409`），`rel_path` 同理（`tree.rs:411-423`）。不存完整路径是其主要内存优化。
- **但仍存在的重复**：同一 basename 在不同目录各存一份 `Box<str>`，没有字符串驻留/后缀压缩；扫描期每个 `Pending` 同时有 `PathBuf` 与 `name: Box<str>`（`scanner.rs:174-180`、`scanner.rs:302-313`）；目录名在 flatten 时 `d.name.clone()` 拷贝一份（`scanner.rs:387`、`scanner.rs:420`）。

### 3. 目录变更检测与“只看目录 mtime”的风险

实现：
- 复用条件（`scanner.rs:226-238`）：前次节点是未删目录、`complete`、`!unreadable`、`mtime != 0`、`node.mtime == mtime`、且 `mtime < tree.scanned_at() - MTIME_SLACK_NS`（2s）。
- 复用行为（`scanner.rs:344-397`）：遍历前次子项；子目录做一次 `lstat`（`scanner.rs:356`）确认仍是目录并取新 mtime；文件若 `size >= 16MiB` 重新 `stat`（`scanner.rs:372-375`），其余沿用旧 size/mtime；不读目录。
- 复用前提还包括同根路径、旧扫描带文件日期、exclusion 列表相同（`scanner.rs:517-524`、`same_paths` `scanner.rs:557-565`）。

风险（源码可直接推出，未做运行时复现）：
1. **原地修改的小文件不可见**：文件内容/size 变化不改变父目录 mtime；只有 ≥16MiB 才重测（`REMEASURE_FROM`，`scanner.rs:34`）。小于 16MiB 的日志、数据库、缓存会保留旧 size。
2. **文件 mtime 陈旧**：复用目录内未重测文件的 `mtime` 保留上次值，影响年龄过滤（`tree.rs:545-571`）与展示。
3. **硬链接重复计数**：`first_link`（`scanner.rs:208-218`）只在 `read_dir` 中对文件调用（`scanner.rs:316-321`），`reuse_dir` 不登记 inode。若一个链接位于复用目录、另一个链接出现在变更目录/新扫描，后出现的链接会被当作首次计入。
4. **时间边界**：粗粒度/未来时间依赖 2s slack 保护；若目录 mtime 落在未来或接近扫描时刻则永不复用（安全但退化为全量）。
5. **排除变化全局失效**：任一 exclusion 改动导致整次扫描不复用（`same_paths` 直接失败），粒度较粗。
6. **不检查 ctime/ino**：目录被替换为同 mtime 的另一目录时无法识别（MuxLayer `snapshot.rs` 同时检查 ino 与 ns 级 mtime）。

### 4. Collector 是否处理物理重叠？

- Collector 的“重叠”只有 **树祖先覆盖**：`covered_ids`（`src-tauri/src/main.rs:1024-1035`）对每个选中节点沿 `ancestors` 检查是否有祖先也在集合中；`resolve_items` 返回 `covered` 标志（`main.rs:1038-1055`）；`trash_nodes` 跳过 `root`、`Hidden` 与被覆盖项（`main.rs:1104-1120`）。
- **没有硬链接别名/APFS clone 的物理重叠处理**：扫描期后遇到的硬链接节点 `size=0`（`scanner.rs:316-321`），`Tree::remove` 按节点 `size` 累加 freed（`tree.rs:717-765`），因此删除 size=0 的别名时报告 0 字节；同时选中两个硬链接别名不会合并/提示。APFS clone 完全没有识别（`listing.rs` 未请求 clone 字段）。
- 重复文件搜索仅用 Unix `identity` 排除硬链接（`duplicates.rs:269-281`），Windows 不排除。

### 5. macOS / Windows 枚举

- **macOS**（`listing.rs:226-499`）：`getattrlistbulk`（`listing.rs:327-389`）；线程本地 256KiB 缓冲（`listing.rs:303-305`）；属性为 `RETURNED_ATTRS|NAME|DEVID|OBJTYPE|MODTIME|FILEID` + `LINKCOUNT|ALLOCSIZE`（`listing.rs:330-343`）；目录 size 恒为 0（`listing.rs:472-473`）；逐条解析失败计数（`listing.rs:409-412`）；任何错误或 `errors>0` 回退 `read_dir + lstat`（`listing.rs:67-84`、`listing.rs:87-124`）。
- **Windows**（`listing.rs:188-206`）：走通用 `list_dir_std`（`std::fs::read_dir` + `entry.metadata()`），`disk_size` 用 `md.len()`，仅对 `FILE_ATTRIBUTE_OFFLINE / RECALL_ON_OPEN / RECALL_ON_DATA_ACCESS` 返回 0。`fill` 的 dev/ino/nlink 仅在 `cfg(unix)` 填充（`listing.rs:161-171`），故 Windows 无文件身份与硬链接数；`first_link` 非 Unix 恒 true（`scanner.rs:220-223`）；卷边界在 `volumes.rs:354-359` 明确为空规则。

### 6. 增量扫描与历史 diff

- **首次全量 / 后续增量**：`ScanOptions.previous: Option<Arc<Tree>>`（`scanner.rs:42-53`）；`run_scan` 在非 `full` 时从磁盘加载同根 `.2ds`（`main.rs:548-567` 附近）；`full=true` 跳过 previous。
- **中断续扫**：保存的 partial 树 `complete=false`，未完成目录 `complete=false`，下次作为 previous 时未完成目录会被正常 `read_dir`。
- **历史 diff**：只保留“当前 + 上一份”两代（`.prev`，由 `write_scan` 在保存时间戳不同的新扫描时，若现有文件为完整扫描则改名为 `.prev`，`main.rs:261-273`；`previous_file`/`previous_ms`/`previous_after_save` 在 `main.rs:191-210` 附近）；`KEEP_SAVED_SCANS = 12`（`main.rs:28`）只用于“保存的扫描”列表，不保留 12 代 diff 历史。
- `load_comparison`（`main.rs:746-775`）按需加载 `.prev` 并调用 `Tree::compare_with`（`tree.rs:627-670`），在内存中构造 `previous: Vec<u64>`（每节点 8B）后释放前一棵树；diff 只按名字匹配，重命名视为删除+新增，且忽略隐藏空间。

### 7. 未归属空间（unowned space）

- 见 F9：`add_hidden_space`（`main.rs:298-306`）只在根目录等于挂载点时计算 `used - tree.size`（`used = total - available`），阈值 `>64MiB && > used/200`；`Tree::add_hidden_space`（`tree.rs:340-363`）追加 `Kind::Hidden` 子节点到根；`store.rs:12-14` 明确不存隐藏空间，`open_saved` 重新计算（`main.rs:483-505`）。
- 2drivescan 把 `Hidden` 作为根的子节点参与 `view`/`largest_files`/`search` 排除（`tree.rs:680`、`tree.rs:557`），`compare_with` 跳过 Hidden 且 `delta` 对 Hidden 返回 None（`tree.rs:159-161`、`tree.rs:644-646`）。

### 8. 压缩与快照格式

- 见 F7：文件头 `"2DSCAN"` + `u16 version(2)` + `u32 header_len` + 明文 header（根路径、时间、耗时、complete、size/files/dirs/unreadable/nodes、v2 标志与 excluded 列表），再 `scanned_at i64`，主体为 `lz4_flex::frame::FrameEncoder`（`store.rs:247-288`）。
- 目录记录只存自身 size（`n.size - sum(children.size)`，`store.rs:270-274`），加载时逆序把 size/items/cats 累加回父节点（`store.rs:388-407`）；`Category::dominant` 重新计算。
- 上限校验：名称 ≤64KiB（`store.rs:131-135`）、头 ≤1MiB（`store.rs:308-310`）、excluded ≤10k（`store.rs:192-194`）、节点预分配 ≤50M（`store.rs:329-330`）；但无内容校验和/CRC，无块索引，加载需要从头解压全部记录。

### 9. 卷边界

- 见 F10。要点：`allowed_devices` 仅在 Unix 生效（`scanner.rs:196-205`）；子目录入队时检查 `e.dev`（`scanner.rs:303`），跨设备子目录直接跳过（不计入 hidden 之外的显式项）。macOS `options_for`（`volumes.rs:306-343`）在根为 `/` 或 `/System/Volumes/Data` 时允许 system+data 两个 dev；Linux `options_for`（`volumes.rs:250-303`）从 `/proc/self/mounts` 排除根下的非同一来源挂载点，并把 `/proc /sys /dev /run` 加入 exclude。

### 10. 云占位符

- 见 F12。macOS 通过进程级 `setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, IOPOL_MATERIALIZE_DATALESS_FILES_OFF)`（`listing.rs:286-295`）禁止本进程触发下载；列举返回 `EDEADLK` 时 `classify` 归为 `CloudOnly`（`listing.rs:54-64`），`read_dir` 返回空 `DirTmp` 且 `complete=false`（`scanner.rs:277-278`）。Windows 按属性返回 0（`listing.rs:188-206`）。macOS 未对单文件请求任何 dataless/recall 标记。

### 11. 子组件许可

- 见“元信息与许可”。结论：仓库自身（`scan-core`、Tauri app、`ui`、`website`）均为 MIT；没有随仓库附带的第三方许可清单/目录（只有根 `LICENSE`），因此“子组件代码许可”= MIT 可确认，第三方依赖（如 `lz4_flex`、`rayon`、`xxhash-rust`、`tauri` 等）的实际许可需在复用前用 `cargo metadata` / `cargo deny` 再核对。`docs/cleanup-rules.md:1-10` 声明清理规则为 clean-room。

---

## 对 MuxLayer 可执行建议（本报告内）

1. **拒绝** mtime-only 目录复用与 Windows 逻辑大小/无身份口径；保持 MuxLayer 现有 `inventory` 的 allocated/identity/dataless 语义。
2. **调整**：把 `unknown_unattributed_bytes`（`disk.rs` 的 coverage 字段）提升为显式“未归属空间”展示/字段，借鉴 2drivescan 的阈值与“仅挂载点根”约束，但必须披露 excluded/权限/快照/clone 不确定口径，不做假目录。
3. **调整**（实验项）：内存树/持久化快照中去掉每节点完整路径，改为 parent+name 懒重建，借鉴 `Tree::path_of` 与 `find_path` 的取舍；先做体积/内存 A/B。

## 未验证与限制

- 本报告只做源码阅读，未运行任何测试或基准；所有“估算字节数”“延迟/内存影响”均为静态推导，需实验验证。
- 未审计 `website/` 下的 Laravel 依赖许可，也未运行许可证扫描。
- 未验证 macOS/Windows 运行时行为（`getattrlistbulk`、属性位、`EDEADLK`、云占位符），结论均来自源码与注释。
