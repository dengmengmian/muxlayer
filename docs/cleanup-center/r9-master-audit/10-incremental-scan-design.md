# 10 增量扫描设计

## 1. 现状能力与边界（CONFIRMED）

- 仅内存共享快照支持 `plan_incremental_refresh`/`apply_incremental_refresh`（`snapshot.rs:1102-1565`）：
  - 目录 `mtime_ns + ino` 变化 → 重新 `read_dir` 该目录并对新增子目录递归；未变目录 → 只对快照中记录的 ≥256 KiB 文件逐个 `lstat` 检查 `size/mtime/ctime/ino/dataless`；
  - 新增/删除/大小变化/目录移动等部分场景有单元测试（`snapshot::tests::incremental_refresh_detects_add_modify_delete_and_move`）；
  - 计划-提交两阶段（只读计划不持写锁；提交 CAS generation），取消/失败不污染旧快照；
  - **限制**：文件内容变化但 size/mtime/ctime 全被恢复时无法发现（若 ctime 变化可发现，但用户可用工具改 mtime 无法改 ctime，除非文件系统级恢复）；`<256 KiB` 文件不入快照（新增/删除可通过目录 mtime 发现数量，但具体跟踪不到）；基线 `files_total/total_allocated/total_logical` 不更新（`baseline_after_incremental_refresh`）；无事件日志、无跨重启、无权限变化事件、无卷离线和重挂载处理；无 FSEvents/USN。
- 因此当前只能称“进程内元数据级局部刷新”，**不是**需求中的真实增量扫描。

## 2. macOS FSEvents 设计

| 要点 | 设计 |
|---|---|
| API | `FSEventStreamCreate` + `kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagWatchRoot` + `kFSEventStreamCreateFlagUseCFTypes`；按卷（`kFSEventStreamEventIdSinceNow` 首次后持久化 eventId）创建 per-disk stream |
| 持久标识 | `FSEventStreamEventId`（保存 per-volume 上次处理成功的 eventId / `fseventsd` 持久 id）；配合 `kFSEventStreamCreateFlagPersistent`?（持久化由 eventId 语义保证，实际持久流需 `FSEventStreamSetDispatchQueue` + eventId 保存） |
| 丢失/异常标志 | 处理 `kFSEventStreamEventFlagMustScanSubDirs`、`UserDropped`、`KernelDropped`、`EventIdsWrapped`、`RootChanged`、`Mount`/`Unmount`、`HistoryDone`：任一出现 → 对对应根/目录强制全量子树重扫，不能只应用事件 |
| 卷身份 | 保存 volume UUID + mount path；重挂载/换路径/新卷 → 重建 stream；事件路径在卷内解析 |
| 首次扫描竞争 | 标准做法：**先启动/记录 eventId（NeverNow 保存 id），再做全量扫描，然后重放 eventId 之后的缓冲事件**（或扫描后向 FSEvents 请求 sinceEventId），确保扫描期间变化不丢；无法保证时把扫描根标 dirty 重扫 |
| 文件级语义 | FileEvents 给出路径但重命名/删除可能只给部分信息 → 对事件路径做 lstat：不存在→标删除；存在→比较身份/大小/mtime 更新；目录事件标 dirty 子树；事件缓冲区有 coalesce，不能假设事件顺序 |
| 资源/权限 | FSEvents 默认用户可读自身 home；系统目录/TCC 受限需 Full Disk Access；流失败/停止要回报状态而非静默；不常驻也必须支持“增量刷新按钮”（sinceEventId 持久化）与可选后台低优先级监听 |
| 索引一致性 | 事件只是 dirty 线索，最终以 lstat/枚举结果为准；原子提交 generation；事件丢失→全量重建该子树 |

## 3. Windows USN Journal 设计

| 要点 | 设计 |
|---|---|
| 查询 | `FSCTL_QUERY_USN_JOURNAL` → `UsnJournalID`、`FirstUsn`、`NextUsn`、`LowestValidUsn`、`MaxUsn` |
| 增量读取 | `FSCTL_READ_USN_JOURNAL`：`StartUsn=cursor.next_usn`、`UsnJournalID` 校验、`ReturnOnlyOnClose=TRUE` 可减少噪音（但重命名/移动仍会出现）；`USN_RECORD_V2` 的 `FileReferenceNumber`/`ParentFileReferenceNumber`/`Reason`/`FileName` 映射到 FileEntry |
| 失效条件 | journal id 变化（删除重建）、`start < LowestValidUsn`、journal 不存在、卷非 NTFS、卷 offline/remount（VolumeGUID 变化）、读取错误 → 全量重扫 / 兼容模式 |
| 重命名/移动 | `USN_REASON_RENAME_NEW_NAME`/`RENAME_OLD_NAME` 成对、父引用变化 → 更新 FileEntry 的 dir/name，不重新读内容 |
| 删除/创建/大小变化 | `FILE_DELETE`/`FILE_CREATE`/`DATA_EXTEND`/`DATA_TRUNCATE`/`DATA_OVERWRITE` → 标 dirty/重 lstat；`BASIC_INFO_CHANGE`/`CTIME_CHANGE` 同样 |
| ReadDirectoryChangesW | 仅作进程内实时通知的补充；`ERROR_NOTIFY_ENUM_DIR` 溢出 → 全量重扫；不持久，不做跨重启 cursor |
| 非 NTFS/无管理员 | 降级：无 USN → 目录 mtime/ino 检查 + 过期全量；标 `incremental=unsupported`，绝不复用陈旧索引 |

## 4. 统一增量流程

```text
[start scan(scope)]
1. 读取 ChangeCursor（FSEvents eventId / USN journalID+nextUsn）与上代索引
2. 验证：卷身份/文件系统/API 能力未变；cursor 在有效范围；否则全量重建
3. 启动事件流/记录 sinceId（防竞争）→ 首次全量（流式写入索引）
4. 消费事件 → DirtyDirectory/FileChange 集合
5. 对 dirty 目录重新枚举；对单文件变更重 stat/更新（内容哈希缓存按需失效）
6. 生成新 ScanGeneration（规则/保护版本一并记录），原子提交
7. 事件丢失/异常 → 提升为全量子树重扫并标记 coverage
```

## 5. 必须验证的 20 个增量场景（测试契约）

| # | 场景 | 预期方法/判定 |
|---|---|---|
| 1 | 完整扫描后无变化 | 增量耗时/读取量应接近事件空转；结果与完整扫描逐项一致 |
| 2 | 新增单文件 | 事件/目录 mtime → 加入，文件大小/身份正确 |
| 3 | 删除单文件 | 标记/移除，聚合减少 |
| 4 | 文件大小变化 | size/alloc 更新（含 <256 KiB，不能只靠快照记录） |
| 5 | 内容变化但大小不变 | ctime/mtime 更新；哈希缓存失效（不能只靠 mtime） |
| 6 | 修改 mtime 被恢复 | 不轻信 mtime；依赖 ctime/inode 或内容校验；若仅靠 mtime → 必须标记无法检测的边界 |
| 7 | 目录整体移动 | 事件给出 rename/移动；索引 dir id 不变或重建子树；路径更新 |
| 8 | 大目录重命名 | 不逐文件重写/不全量；父引用变更；无重复计数 |
| 9 | 跨磁盘移动 | 源卷删除 + 目标卷新增；volume 边界正确 |
| 10 | 删除后同名创建 | 身份（ctime/ino/file id）不同 → 不得沿用旧记录/旧哈希 |
| 11 | 硬链接新增/删除 | nlink 变化、去重口径更新；删除一个链接不得释放共享空间 |
| 12 | 批量构建大量文件 | 事件洪泛/队列有界；合并/节流；USN 批量读取；内存有界；失败回退 |
| 13 | 索引写入中断 | 事务回滚/旧 generation 可读；重启后不会把半成品当完成；恢复流程验证 |
| 14 | 扫描过程中变化 | 事件重放/第二次校验；扫描期间新增/删除/重命名不丢 |
| 15 | 监听事件丢失 | FSEvents drop flags / USN wrap / ReadDirectoryChangesW overflow → 全量子树重建并标 coverage |
| 16 | 权限变化 | 原本不可读→可读或反之：重扫该目录；不能保留 stale 成功状态 |
| 17 | 磁盘离线/重新挂载 | volume uuid/挂载点变化 → cursor 失效；重新基线；不把外盘当删除或复用旧数据 |
| 18 | 隔离文件恢复 | 恢复写回事件/索引更新；恢复目标冲突时一致 |
| 19 | 用户从其他程序恢复文件 | 与新建/重命名同路径；身份校验 |
| 20 | 事件连续性无法证明 | 明确降级全量并标 `index_partial/invalid`，不声称已增量一致 |

每个场景必须与“独立完整扫描”结果对账（文件集合/大小/分配/目录聚合），不能只断言“没有报错”。本轮仅验证了现有实现的子集（快照单元测试覆盖 1/2/3/4/7/部分 10；缺事件丢失/权限/重挂载/大目录/内容不变等），新设计实施时必须补齐夹具与真实系统验证。

## 6. 结论

- 当前增量不是真增量：无持久 cursor、无事件流、记录覆盖小文件缺失、基线不更新。
- 目标实现以“**事件流只做 dirty 提示 + 索引查询 + 定期/异常全量重建**”为核心；FSEvents/USN 的丢失标志不可忽略；对 Windows 非 NTFS 和权限不足必须有真实降级路径，不得用假数据填充。
