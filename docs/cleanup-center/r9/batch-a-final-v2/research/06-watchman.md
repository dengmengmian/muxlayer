# 06 watchman：文件变更时钟、Changes Since、事件队列与游标机制研究

- 研究对象：`facebook/watchman`，固定提交 `6f616d265681f734c8c333550bbab2f5bfcff595`（`git log -1`: `6f616d2 2026-12-31`）
- 本地只读源码：`/private/tmp/muxlayer-r9-a3-src/watchman`（下文 `watchman/...` 均相对此目录）
- 许可证：MIT（`LICENSE:1-3`）
- 研究方法：仅阅读源码、测试、`watchman/docs/sync.md`、LICENSE；**未构建、未运行、未执行仓库脚本**。所有结论为静态源码事实，未做运行时验证。
- 注：MuxLayer 的 `src-tauri/src/cleanup/unified.rs` 在本次研究期间存在并行修改，MuxLayer 侧行号以本次读取快照为准，符号名为准。
- MuxLayer 对照源码：`crates/muxlayer-index/src/watcher.rs`、`crates/muxlayer-index/src/incremental.rs`、`crates/muxlayer-index/src/sync.rs`、`src-tauri/src/cleanup/unified.rs`、`docs/cleanup-center/r9/batch-a12-final/issue-and-review-register.md`

## 结论

watchman 的增量模型是**常驻进程 + 每个 watch root 一棵内存文件树 + 单 IO 线程 + 进程内单调 tick 时钟**：

1. watcher（FSEvents/inotify 等）只产生“需要检查哪些路径”的提示，IO 线程重新 `stat`/枚举后才更新事实（`InMemoryView::statPath`、`crawler`）。
2. 文件节点同时保存 `otime`（最近观察到的变更 tick）与 `ctime`（首次出现/从不存在变为存在），变更列表按 `otime` 排序，`Changes Since` 就是按 clock tick 走这条倒序链表。
3. **clock 字符串 `c:<start_time>:<pid>:<root_number>:<ticks>` 是会话内游标**：进程重启、root 编号变化、clock 早于 age-out 水位、named cursor 丢失，一律降级成 `fresh_instance`（只返回当前存在的文件，删除信息不可得）。
4. 删除用**墓碑节点**表示：`file->exists=false` 但节点留在树里并更新 `otime`，因此非 fresh 的 since 查询能看到“已删除”；`ageOut` 之后删除节点被清除，并使更老的 clock 变成 fresh。
5. 事件合并发生在两处：内核/FSEvents 的路径+flag 合并；`PendingChanges` 基数树按路径合并 flag，父级递归项可裁剪后代待处理项。**队列无容量上限、无时间防抖**；溢出/丢事件通过 `scheduleRecrawl` 整树重爬或 `W_PENDING_IS_DESYNCED` 处理。
6. 一致性边界不是 watcher，而是**查询前的 cookie 同步 + settle/recrawl**；watchman 文档明确说明 macOS FSEvents 上 cookie 不可靠。

对 MuxLayer 的判断：**只借 event + cursor 模型，不引入常驻 Watchman 服务**。MuxLayer 现有的 `EntryKind`/`RefreshIntent` 折叠、有界队列、丢失连续性→全量重建、持久化 cursor 已覆盖 watchman 的核心安全边界；需要补的重点不是再引入一层常驻树，而是：

- 给消费方补**显式的 `fresh_instance`/删除不可得语义**（当前用 `truncated` 混表“列表被截断”和“全量重建、删除未知”两种含义）；
- 保留 `ChangeSet` 的 `removed_entries`/`invalidated_subtrees` 作为“Changes Since 的删除面”，并明确全量重建后消费方必须按 fresh 处理；
- 不采用 watchman 的无界内存 pending 队列、named cursor 副作用推进、FSEvents cookie 同步、watchman 查询语言、全量内存文件树。

## 对比表

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
|---|---|---|---|---|---|---|---|---|---|
| watchman | 6f616d265681f734c8c333550bbab2f5bfcff595 | MIT | `watchman/watchman_file.h:14-37`; `watchman/Clock.h:20-23,80-89`; `watchman/root/iothread.cpp:270`; `watchman/InMemoryView.cpp:375-385`; `watchman/InMemoryView.h:160-165` | `struct watchman_file`（`otime`/`ctime`/`exists`/`stat`）、`ViewDatabase::markFileChanged`、`ClockStamp`、`mostRecentTick_` | 每次 IO 线程处理批前 `mostRecentTick_++`；变更文件写入 `otime=当前tick` 并移到最近变更链表头；clock 字符串 `c:start:pid:root:ticks` 由 `ClockPosition` 生成 | tick 是批级而非事件级；重启后 pid/start/root 变化使旧 clock 失效；只有时间/tick 无内容版本；依赖单 IO 线程串行更新 | `ChangeSet` 用 `previous_generation/new_generation` + `event_cursor` + 条目级 `ChangeEntry`（`incremental.rs:32-66`）；`EventQueue` 用 `cursor=max(event.cursor)`（`watcher.rs:158-171,236-243`）；无每文件 tick | 调整：保留 generation+cursor+条目事实，不需要每文件 tick；可补“批内事件序号”仅用于诊断 | 静态源码核对；`watcher.rs` 单测已断言批次 cursor=最大事件 cursor（`watcher.rs:1190-1210`） |
| watchman | 6f616d26 | MIT | `watchman/query/since.cpp:44-99`; `watchman/InMemoryView.cpp:566-594`; `watchman/query/eval.cpp:90-108,197-207` | `SinceExpr::evaluate`、`InMemoryView::timeGenerator`、`w_query_process_file` | since=clock 时 `file->otime.ticks > since.ticks`，从最近变更链表头向后走，直到 `ticks <= since` 停止；fresh instance 仅返回 `file->exists()`；时间戳 since 用 `>=` 且不能提前终止遍历 | 删除项只在非 fresh 且节点未被 age-out 时可见；clock 边界同 tick 的条目不会返回；fresh 下删除信息永久丢失；时间戳模式要扫更长的链表 | `ChangeSet` 有 `added/removed/updated_entries`、`changed_directories`、`invalidated_subtrees`、`truncated`（`incremental.rs:50-66`）；`diff_directory` 产出 removed（`incremental.rs:1361-1414`） | 采用 Changes Since 的“变更+删除事实”语义；调整：为全量重建显式标 fresh（见下行），不要只靠 `truncated` | 静态源码核对；对照 `incremental_test` 26 场景与 `ChangeSet::merge_bounded` 测试 |
| watchman | 6f616d26 | MIT | `watchman/root/iothread.cpp:915-956`; `watchman/InMemoryView.cpp:387-415,491-564`; `watchman/root/ageout.cpp:17-57` | `InMemoryView::statPath`（ENOENT 分支）、`ViewDatabase::markDirDeleted`、`InMemoryView::ageOut/ageOutFile` | 文件不存在时把 `file->exists=false` 并 `markFileChanged`；从未观察过的文件也生成一个 deleted 节点（created+removed 之间被扫到的通知）；目录删除递归标记子文件；`ageOut` 删除超过 `gc_age` 的 deleted 节点并推进 `lastAgeOutTick_` | 墓碑占用内存直到 age-out；删除节点只靠目录/父目录事件驱动；age-out 使旧 clock 变 fresh；deleted 节点不含删除前内容/大小之外的信息 | MuxLayer 不做墓碑：目录重枚举发现缺失即删行并写 `ChangeEntry(change="removed")`，子树删除写 `invalidated_subtrees`（`incremental.rs:1361-1414`）；`ChangeSet` 保留删除事实直到消费合并 | 采用“删除作为一等变更事实”；拒绝常驻墓碑树（持久索引的当前真相同步扫描发现，无需保留已删行） | 静态源码核对；建议补“全量重建后 removed 不可得，消费方按 fresh 处理”测试 |
| watchman | 6f616d26 | MIT | `watchman/Clock.cpp:141-209`; `watchman/root/ageout.cpp:38-57`; `watchman/query/eval.cpp:197-231`; `watchman/query/parse.cpp:230-233` | `ClockSpec::evaluate`、`QuerySince::Clock::is_fresh_instance`、`Root::performAgeOut` | fresh 判定：clock 来自不同 pid/start 且不可续用、rootNumber 不一致、ticks 小于 `lastAgeOutTick`、named cursor 不存在或已过期；fresh 查询只返回现存文件并回传 `fresh_instance:true`；支持 `empty_on_fresh_instance` 跳过结果 | fresh 是查询响应里的隐式标志，消费方忽略就会把“只含现存文件”误当增量；age-out 会让旧 cursor 变 fresh；其它进程 clock 默认 fresh（除显式 resume） | 全量重建时 `info.changes.truncated = true`、`info.changed = true`（`unified.rs:1458-1464`）；`events_lost` 直接走 full（`sync.rs:614,750-755`）；没有 `fresh_instance` 字段 | 调整：在 `IncrementalReport`/`ChangeSet` 增加显式 `fresh_instance`（或 `deletions_unknown`），消费方在 fresh 时不得复用旧缓存删除集合 | 静态源码核对；建议回归：full rebuild ⇒ 五模块全量重算（现有 truncated 行为）且新字段可断言 |
| watchman | 6f616d26 | MIT | `watchman/root/threading.cpp:20-45`; `watchman/root/iothread.cpp:33-104,205-246,470-487`; `watchman/watcher/fsevents.cpp:739-752`; `watchman/watcher/inotify.cpp:256-258,389-400`; `watchman/PendingCollection.h:69-77` | `Root::scheduleRecrawl`、`InMemoryView::stepIoThread`、`FSEventsWatcher::consumeNotify`、`InotifyWatcher::processInotify`、`W_PENDING_IS_DESYNCED` | FSEvents `UserDropped/KernelDropped`、inotify `IN_Q_OVERFLOW`、root inode 替换、内部状态找不到 wd 时调用 `scheduleRecrawl`，置 `shouldRecrawl` → `done_initial=false` → 下一次 fullCrawl；desync flag 存在时 `processAllPending` 返回 `IsDesynced::Yes` 并 `abortAllCookies` | 整树 recrawl 昂贵；只记录 warning/计数；`MustScanSubDirs` 与 dropped 区分：单独 MustScanSubDirs 只做该路径递归（`fsevents.cpp:789-792`）；可能反复 recrawl | FSEvents drop/wrap/root-changed、USN 异常、队列溢出统一置 `lost_continuity`（`watcher.rs:267-270,724-745,940-941,997-1009`）；`apply_dirty` 收到 `ReconcileScope` 直接 `requires_full_rescan` 且回滚（`incremental.rs:539-548`）；`sync.rs` 回退 full | 采用“连续性丢失绝不信任局部提示，回退全量校准”；调整：可参照 MustScanSubDirs 语义对单路径丢失做有界局部校准，但必须证明范围，否则保持全量 | 静态源码核对；需补 FSEvents drop/wrap/rootChanged 与 USN wrap 的单元测试（当前仅真实 FSEvents 用例 `watcher.rs:1351-1394`） |
| watchman | 6f616d26 | MIT | `watchman/PendingCollection.h:27-83,121-196`; `watchman/PendingCollection.cpp:60-85,144-147,165-284`; `watchman/root/notifythread.cpp:50-68` | `PendingChanges`/`PendingCollection`、`PendingFlags`、`PendingChanges::add/consolidateItem/maybePruneObsoletedChildren/isObsoletedByContainingDir` | 按路径插入基数树；同路径合并 flag；父项带 `W_PENDING_RECURSIVE` 时裁剪后代（cookie 除外）；notify 线程循环消费 watcher，达到 `WATCHMAN_BATCH_LIMIT` 或不再 ready 后整体 `append` 到 IO 队列；没有时间防抖 | 队列无容量上限；不保存事件动作/类型，只保存待处理 flag，之后靠 `stat` 推断；合并只覆盖 CRAWL_ONLY/RECURSIVE/NONRECURSIVE_SCAN/DESYNCED；父递归项会吞掉后代所有细节（仅 cookie 特判）；无防抖/最大等待 | `EventQueue` 有界 512、debounce 300ms、max_wait 2s（`unified.rs:804-809`），`BTreeMap<PathBuf, PendingDirty>` 保留 `intent/kind/original_path/cursor`；溢出置 `lost_reason`（`watcher.rs:291-296`）；父 `Subtree` 覆盖后代，父 `Direct` 不吞子 `Subtree`（`watcher.rs:268-307`） | 采用 MuxLayer 现有有界队列+显式 intent 合并；拒绝 watchman 无界 pending 树与“丢弃事件类型只留 flag”的做法；防抖保留 | 静态源码核对；`watcher.rs` 6 个队列单测；`incremental_test` scenario 21/22 |
| watchman | 6f616d26 | MIT | `watchman/PendingCollection.h:38-46`; `watchman/watcher/fsevents.cpp:787-827`; `watchman/watcher/inotify.cpp:358-374`; `watchman/root/iothread.cpp:993-1022,1052-1079` | `W_PENDING_NONRECURSIVE_SCAN`、`FSEventsWatcher::consumeNotify`、`InMemoryView::statPath` | FSEvents 有 per-file 模式时：仅 `MustScanSubDirs` 或 `ItemRenamed` 置递归，其它事件只对该路径 `stat`，并在创建/删除/改名时额外合成父目录事件（补目录 mtime 变化）；无 per-file 模式时每个事件置 `NONRECURSIVE_SCAN`（重新 stat 该目录直接子项）；inotify `IN_CREATE/IN_DELETE` 置递归并合成父目录事件；`statPath` 中目录新建/inode 变化才递归 | FSEvents `ItemRenamed` 与 `MustScanSubDirs` 放在同一 `if`，使 793-796 的 `else if ItemRenamed → NONRECURSIVE_SCAN` 成为死分支：改名总被放大为递归；目录元数据依赖父目录合成事件；无文件级事件的平台要逐子项 stat | MuxLayer `EntryKind`+`RefreshIntent` 区分文件/目录/子树（`watcher.rs:36-73`）；文件事件折到父目录 `RefreshDirectChildren`；目录 `Modified/Other` 额外刷新自身直接子项（`watcher.rs:203-234`）；新目录/目录身份变化才子树或回退父刷新（`incremental.rs:576-626`） | 采用 MuxLayer 的显式 intent 模型（比 watchman flag 更细）；不复制死分支；注意 MuxLayer 对 rename 是否需像 watchman 一样合成父目录刷新需用真实 FSEvents rename 用例验证 | 静态源码核对；`file_event_folds_to_direct_parent_refresh_not_subtree`（`watcher.rs:1229-1246`）；建议补“目录改名/跨目录移动”真实用例 |
| watchman | 6f616d26 | MIT | `watchman/root/resolve.cpp:132-200`; `watchman/root/iothread.cpp:470-487,993-1022`; `watchman/root/iothread.cpp:798-840`; `watchman/InMemoryView.h:81-137` | `root_resolve`、`ViewDatabase::rootInode_`、`did_file_change`、`InMemoryView::crawler/statPath` | root 用 `realPath` 规范化并禁止 `/`；记录 root inode；crawler 发现 root inode 变化即 `scheduleRecrawl`；每条路径比较 mode/size/nlink/dev/ino/uid/gid/mtime/ctime（忽略 atime/blocks）；文件 inode 变化强制递归；文件↔目录类型变化重建节点 | 只比较元数据，不比较内容；依赖 inode；`realPath` 使 symlink root 以真实路径为身份；大小写敏感由 root 配置决定；inode 复用可能误判 | `IncrementalWriter::begin_with_excludes` 校验 volume_id 与 root 目录 identity（`incremental.rs:306-329`）；`dir_identity_changed`（`incremental.rs:507-529`）；路径目录被替换时改为父目录直接刷新（`incremental.rs:580-603`）；`normalize_inside` 按组件前缀校验（`incremental.rs:2083-2094`） | 采用“root/卷身份 + 目录身份不符即不可增量”的模型；补文件 dev/ino 与类型切换的回归覆盖（文件替换目录、目录替换文件、inode 复用） | 静态源码核对；`incremental_test` 中 identity/root 场景；待补 inode 复用与类型切换用例 |
| watchman | 6f616d26 | MIT | `watchman/query/parse.cpp:287-315`; `watchman/query/since.cpp:44-99`; `watchman/query/suffix.cpp:22-122`; `watchman/query/name.cpp:19-200`; `watchman/query/dirname.cpp:23-193`; `watchman/query/type.cpp:19-134`; `watchman/query/intcompare.cpp:89-144`; `watchman/query/empty.cpp:18-99` | `parseQuery`、`SuffixExpr`、`NameExpr`、`DirNameExpr`、`TypeExpr`、`SizeExpr`、`ExistsExpr`/`EmptyExpr` | 查询先由 since/path/glob 生成候选（`timeGenerator/pathGenerator/globGenerator/allFilesGenerator`），再逐文件评估表达式；字段懒取与批量化；时间戳 since 不能提前停 | 通用过滤是逐文件求值，没有针对 name/type/size 的持久索引；复杂 glob/pcre 代价高；since 时间戳要扫更多节点；查询结果受 age-out/fresh 影响 | MuxLayer 走 SQLite 索引查询（按路径/大小/模块）而非客户端查询表达式；`ChangeSet` 只用于失效判断（`unified.rs:1893-1987`） | 拒绝 watchman 查询语言与内存树；保留 SQL 索引查询；如 UI 需要筛选可借用 `exists/empty/relative_root` 语义但不要逐文件路径扫描 | 静态源码核对；无需新验证，仅作为设计边界 |
| watchman | 6f616d26 | MIT | `watchman/Clock.cpp:98-101,173-209`; `watchman/root/Root.h:291-292`; `watchman/root/ageout.cpp:44-57`; `watchman/cmds/debug.cpp:44-70` | `ClockSpec::NamedCursor`、`Root::Inner::cursors` | named cursor 把名字映射到 ticks；查询带 `n:name` 时读取旧 ticks（缺失/过期→fresh），并**立即把 cursor 推进到本次 clock 位置**；cursor 随 age-out 清理 | 只在内存，不随 state 持久化；读查询有副作用地推进 cursor；并发/重试/崩溃丢失窗口；多客户端共享同名 cursor 会互相推进 | MuxLayer cursor 持久化在 `index_change_cursors`（`incremental.rs:2114-2139,786-799`）；仅在增量提交成功时写入；`RootWatcher::latest_cursor` 对 resumed FSEvents 只取实际收到事件 id（`unified.rs:247-283`） | 采用 MuxLayer 的“持久化、提交后推进” cursor；拒绝 watchman 的“查询即推进”内存 cursor | 静态源码核对；`tests/incremental_test.rs:643`、`tests/index_test.rs:103` 验证 cursor 读取 |
| watchman | 6f616d26 | MIT | `watchman/watcher/fsevents.cpp:160-319,645-685`; `watchman/docs/sync.md:39-90` | `FSEventsWatcher::fse_callback`、`attemptResyncOnDrop_`、`FSEventsWatcher::flushPendingEvents` | fseventsd 在 callback 前按路径合并 flag（`Removed` 优先于 `Renamed/Created/Modified`，`fsevents.cpp:752-766`）；丢事件时若允许 `fsevents_try_resync` 用 `last_good` 事件 id 重建流，否则把 drop 传播给 consumeNotify 触发 recrawl；`EventIdsWrapped` 直接 recrawl；`HistoryDone` 跳过 | 合并粒度由内核决定并可能丢失单文件细节；乱序不可控；`FSEventStreamFlushSync` 不保证内核队列排空；文档明确 macOS 没有可靠 cookie 同步 | MuxLayer 同样以 flag 优先级映射事件（`watcher.rs:752-766`）；`MustScanSubDirs/UserDropped/KernelDropped/EventIdsWrapped` 置 lost，`RootChanged` 覆盖为 root_changed（`watcher.rs:724-745`）；`armed_event_id` 在 stream 启动后记录（`watcher.rs:596-601`），resume 时只前移真实收到的事件 | 采用“FSEvents 只当提示 + drop/wrap/rootChanged 即丢连续性”；拒绝 macOS cookie 同步；可评估 `attemptResyncOnDrop` 语义，但 MuxLayer 当前全量重建更简单可靠 | 静态源码核对；仅真实 FSEvents 测试 `watcher.rs:1351-1394`；建议加 drop/wrap 标志注入单测 |
| watchman | 6f616d26 | MIT | `watchman/root/iothread.cpp:680-796,449-620`; `watchman/watcher/fsevents.cpp:787-799`; `watchman/watcher/inotify.cpp:256-258`; `watchman/root/threading.cpp:20-45` | `InMemoryView::crawler`、`crawlerParallel`、`CrawlerFileSystem` | 递归爬取可用 ParallelWalker 并行；目录哈希表按 `st_nlink` 与 `hint_num_files_per_dir` 预分配；递归父 pending 裁剪后代；FSEvents `MustScanSubDirs`→该路径递归，inotify 溢出→整树 recrawl | 大目录/大批量变更会被放大为递归子树或整树 recrawl；内存 pending 无上限；无目录级 cursor；并行爬取与 watcher 并发启动需要额外协调 | MuxLayer 默认 `RefreshDirectChildren`，只有新目录/子树显式请求才递归（`watcher.rs:48-61`；`incremental.rs:580-626`）；队列有界且溢出→lost→full（`watcher.rs:291-296`） | 拒绝“文件变更放大为父/根递归重扫”（R9-086/087 同类）；采用有界队列溢出→全量校准；不需要 watchman 并行爬取 | 静态源码核对；`incremental_test` scenario 21（真实 HOME 只刷新 1 个目录，`subtree_refreshes=0`）；真实 HOME 基准记录于 `docs/cleanup-center/r9/batch-a12-final/issue-and-review-register.md` |
| watchman | 6f616d26 | MIT | `watchman/docs/sync.md:1-29,61-90`; `watchman/InMemoryView.cpp:1015-1050`; `watchman/root/iothread.cpp:320-332`; `watchman/query/eval.cpp:497-507` | `InMemoryView::syncToNow`、`CookieSync`、`processAllPending` desync 分支 | 写 cookie 文件进被 watch 目录并等待对应通知，认为此前变更都已观察到；desync 时 `abortAllCookies` 强制客户端重建 cookie；查询先 `syncToNow`（cookie + FSEvents `flushPendingEvents` promise）再执行 | cookie 依赖通知顺序；FSEvents 上不可靠（文档明说）；desync 会中止 cookie 使查询失败重试；每次同步写文件、增加延迟 | MuxLayer 没有查询期 cookie 同步；一致性=索引 generation 原子提交 + watcher 先启动后枚举 + 全量构建后 drain 事件再次应用（`unified.rs:1281-1368`）；结果发布在 `publication_lock` 内校验（R9-094） | 采用 MuxLayer 的“listen-before-enumerate + post-drain + 原子发布”边界；拒绝 cookie 文件同步；若未来加即时查询，用 generation barrier 而非 cookie | 静态源码核对；参照 `cleanup_r9_a12_incremental_test`、崩溃矩阵与 R9-094 发布锁测试 |

> 注：`watchman/watcher/fsevents.cpp:789-796` 的 “ItemRenamed → NONRECURSIVE_SCAN” 分支在静态阅读中不可达（前置 `if` 已包含 `ItemRenamed`），属于 watchman 现有代码的保守放大；不是 MuxLayer 需要模仿的行为。

## 关键问题回答

### 1. 文件变更时钟（file change clock）

- 时钟是**每 root、每进程会话的单调 tick**：`InMemoryView::mostRecentTick_` 初始 1（`InMemoryView.h:382`），IO 线程在每轮处理 pending 前 `fetch_add(1)`（`iothread.cpp:270`），同一轮处理的路径共享同一 tick。
- 每个 `watchman_file` 有 `otime`（最近一次观察到变更的 tick+timestamp）与 `ctime`（第一次出现或从 !exists 变为 exists 的时刻）（`watchman_file.h:23-28`；`iothread.cpp:993-1002`）。`markFileChanged` 更新 `otime` 并把节点移到最近变更链表头（`InMemoryView.cpp:375-385`）。
- 对外 clock 字符串 `c:<start_time>:<pid>:<root_number>:<ticks>`（`Clock.cpp:212-238`）；`root_number` 每次 `InMemoryView` 构造 `next_root_number++`（`InMemoryView.cpp:463`）。解析旧版 `c:pid:ticks` 时 `start_time=0, root=0`，必然被当 fresh（`Clock.cpp:48-53`）。
- 局限：粒度是 IO 批，不是单事件顺序；无内容版本；重启后旧 clock 不可续（除非其他进程 clock 且 `resumeOtherProcessClocks`）。

### 2. Changes Since 与 cursor

- `SinceExpr::evaluate`（`query/since.cpp:44-99`）：clock 模式比较 `otime.ticks > since.ticks`（cclock 用 `ctime`）；fresh 模式返回 `file->exists()`；时间戳模式 `>=`，注释说明避免粗粒度时间戳漏变更。
- 生成器：`timeGenerator` 从最近变更链表头走，`f->otime.ticks <= since_clock->ticks` 即停（`InMemoryView.cpp:566-594`）；时间戳模式不能提前停（链表按 tick 而非时间戳排序，`573-581`）。
- 删除文件在非 fresh since 中通过 `exists=false` 的节点返回；fresh 时被 `eval.cpp:90-108` 过滤，只返回现存文件。
- cursor：
  - 外部继续用上次返回的 clock（`clockAtStartOfQuery`，`eval.cpp:520-529`）；
  - named cursor `n:name` 存于 `Root::Inner::cursors`（`Root.h:291-292`），求值时读取并立即推进到当前 position（`Clock.cpp:173-198`），age-out 清除（`ageout.cpp:44-57`），不持久化。
- MuxLayer 对照：`ChangeSet` 承担 Changes Since；`index_change_cursors` 承担持久 cursor（只在成功提交后写，且 `RootWatcher::latest_cursor` 对 resume 场景只取实际交付事件 id）。MuxLayer 的 cursor 语义比 watchman 的 named cursor 更强，不需要改模型。

### 3. fresh instance

- fresh 触发：rootNumber 不同、pid/start 不同且不可续、ticks < `lastAgeOutTick`、named cursor 丢失/过期（`Clock.cpp:151-170,188-193`）；`QuerySince` 默认无 since 时即 fresh（`Clock.h:55`）。
- 行为：fresh 只返回现存文件；`empty_on_fresh_instance` 可跳过结果但仍回 `fresh_instance`（`eval.cpp:203-207`）；结果中 `fresh_instance`、`clock` 供客户端重建缓存（`eval.cpp:255-265` 附近）。
- MuxLayer 缺一个显式的 fresh 标志：全量重建/丢失连续性时只用 `truncated=true` 表达保守重算，而 `truncated` 也用于 ChangeSet 列表截断。建议拆分：`fresh_instance: bool`（全量重建/删除未知）+ `truncated: bool`（变更列表有界截断）。这样消费方可区分“必须全量重算（含删除）”与“条目列表被截断，但 invalidated_subtrees 仍可信”。

### 4. 删除对象表示

- watchman 保留 `exists=false` 墓碑并更新 `otime`；从未观察到的文件也会构造 deleted 节点用于订阅通知（`iothread.cpp:940-956`）。目录删除递归标记子文件（`markDirDeleted`，`InMemoryView.cpp:387-415`）。
- age-out 在 `gc_age` 后清除 deleted 节点并推进 `lastAgeOutTick_`（`ageout.cpp:17-57`、`InMemoryView.cpp:513-564`）。
- MuxLayer 不需要墓碑：持久索引以当前目录重枚举为真相，`diff_directory` 发现缺失即输出 `removed` 并删除行；子树删除在 `ChangeSet.invalidated_subtrees`/`invalidated_subtree_*` 汇总。需要保留的只是“删除事实到消费方”的生命周期（`ChangeSet` 已做）；对“全量重建”必须让消费方知道不能假设删除集合完整。

### 5. 事件队列与合并

- watchman 是“无界 pending 树 + flag 合并 + 父递归裁剪 + stat 后更新事实”；没有防抖、没有容量上限、不保留事件动作。
- 优点：同路径合并、父递归裁剪减少重复 IO；cookie 不被父递归裁剪。
- 缺点：事件类型在进入队列时丢失（只留 flag，靠 stat 推断）；父递归项吞掉所有后代细节；队列可能无界；文件级 FSEvents 的 rename 死分支导致递归放大。
- MuxLayer 更优处：保留 `kind`/`entry_kind`/`original_path`/`intent`/`cursor`，有界 512，溢出即丢失连续性。需要保留这些语义，不要为“省内存”退化成 `BTreeSet<PathBuf>`（历史 R9-088/089 已是反例）。

### 6. recrawl、连续性丢失与大目录变化

- 触发面覆盖 FSEvents drop/wrap、inotify `IN_Q_OVERFLOW`、root inode 替换、内部 wd 丢失、root 不可访问；处理是整树 full recrawl 或 cancel watch（`threading.cpp:20-45`、`iothread.cpp:470-487`、`warnerr.cpp:16-68`）。
- `W_PENDING_IS_DESYNCED` 阻止 cookie 被当同步点，desync 结束时 abort 所有 pending cookie（`iothread.cpp:320-332`）。
- 大目录：并行 crawl、按 `st_nlink` 预分配、递归父裁剪；但单路径 `MustScanSubDirs` 会递归该子树，丢失则整树 recrawl。
- MuxLayer 现有策略（任何丢失→full recalibration）更保守也更贵；若后续要优化，必须证明局部校准范围，否则不建议引入 watchman 的局部递归逻辑。

### 7. watch root、路径身份与查询过滤

- root 身份：`realPath` 规范化 + 禁用 `/`；root inode 变化→recrawl；文件身份用 `dev/ino`，inode 变化强制递归；文件↔目录类型变化重建节点。
- 路径身份是**字符串/规范化路径 + inode**；`resolveDir` 按路径组件建树，symlink 不跟随（`O_NOFOLLOW` 语义由 `openDir`/`lstat` 保证），大小写由 root 配置决定。
- 查询过滤：since/path/glob 生成候选，term 逐文件求值；没有面向 name/type/size 的持久索引，复杂过滤代价高。MuxLayer 走 SQLite 查询，**拒绝**照搬 watchman 查询引擎。

### 8. watch 与一致性边界

- watchman 把“事件观察”和“查询一致性”分开：事件只更新内存视图；查询一致性靠 cookie 同步 + settle；FSEvents 额外 `flushPendingEvents`。同步边界失败（desync）时 abort cookie，强制客户端重试。
- 文档 `watchman/docs/sync.md:39-90` 明确：FSEvents 下 cookie 同步不可靠，因为合并与顺序不保证。
- MuxLayer 的边界是**索引 generation 原子提交 + 发布锁**，并用“先启动 watcher、记录 baseline、再全量枚举、最后 drain 期间事件再应用”关闭 listen/enumerate 竞态（`unified.rs:1281-1368`）。同步请求返回已提交 generation；不需要 cookie。

### 9. 对 MuxLayer 的可执行建议

1. **显式 fresh 标志**：`ChangeSet`/`IncrementalReport` 增加 `fresh_instance`（或 `deletes_unknown`）；全量重建、root/卷身份变化、事件丢失时置 true；消费方据此全量重算模块，不再仅依赖 `truncated`。
2. **规范全量重建后的 `ChangeSet`**：当前 `unified.rs:1458-1464` 只设 `changed`/`truncated`；建议清空 added/removed/updated 列表并设 fresh，避免下游把空列表误当“无新增删除”。
3. **补 FSEvents/USN 丢失标志单测**：目前 `lost_continuity` 路径只有静态代码与真实 FSEvents 用例，缺 MustScanSubDirs/UserDropped/KernelDropped/EventIdsWrapped/RootChanged 注入测试；USN 校验有纯逻辑 `UsnCursorState::validate` 测试（`watcher.rs:1321-1349`），FSEvents 无对应纯逻辑测试。
4. **验证 rename 的父目录刷新**：watchman 在 FSEvents 创建/删除/改名时合成父目录事件（`fsevents.cpp:809-827`）；MuxLayer 文件事件折叠到父目录 `RefreshDirectChildren` 已覆盖普通文件，但目录改名/跨目录移动应增加真实事件回归。
5. **不引入**：常驻 watchman 服务、内存文件树、watchman 查询语言、cookie 同步、无界 pending queue、每文件 tick、named in-memory cursor。

## 验证与证据边界

- 已确认（静态源码）：上述所有 file:line、函数/结构体行为、分支可达性判断。
- 未验证（需 runtime）：FSEvents drop/wrap 的真实复位路径、MuxLayer 对目录 rename 事件的折叠是否总能触发父目录直接刷新、`fresh_instance` 新字段对五模块的实际失效范围。
- 现有测试：`watcher.rs:1189-1349`（队列合并/父子意图/溢出/scope reconcile/USN 状态）、`watcher.rs:1351-1394`（真实 FSEvents create/remove）；watchman 自身有集成测试目录 `watchman/integration/`，本报告未运行。
