# 09 持久化索引设计

## 1. 现有持久化现状

| 数据 | 位置 | 生命周期 | 缺陷 |
|---|---|---|---|
| 开发扫描展示快照 | SQLite `cleanup_scan_snapshots.snapshot_json`（单行 id=1） | 跨重启只读 `historical`；配置/版本/规则变化标 stale；**不含 candidates/asset_candidates/authorized_roots**（`display_view` 清空） | 不能用于计划/执行；无文件级索引；全量 JSON 文本 |
| 共享文件快照（disk） | `CleanupShared.scan_snapshot`（内存 RwLock） | 进程内；磁盘重扫清空；App 重启丢失 | `SnapshotMinRecordedBytes=256 KiB`，只记录大文件；不跨模块共享给 dev/smart/apps |
| 历史/隔离/任务缓存 | SQLite `cleanup_history*`、`cleanup_quarantine`、settings/protections | 持久化 | 与文件索引无关 |
| 智能/应用/磁盘/大文件/重复结果 | 各 JobSlot 内存 + generation | 进程内 | 重启后重新扫描 |
| 增量刷新 | 内存 SNAPSHOT 的 `plan_incremental_refresh`/`apply_incremental_refresh` | 进程内 | 无 FSEvents/USN，仅 mtime/ino 判断目录变化 + 对已记录文件 lstat；`<256 KiB` 不记录；基线总量不更新 |

结论：**当前没有持久化文件级索引，也没有真实增量能力**。SQLite 仅用于展示快照与业务记录。

## 2. 目标索引数据模型（平台共享逻辑 + 平台身份）

```text
Volume(volume_id UUID/string, mount_point, fs_type, fs_capabilities, cluster_size, last_scan_generation)
FileIdentity(volume_id, file_id_kind[inode|ntfs_file_id|weak_path], file_id, link_count_hint)
DirectoryId(integer surrogate), FileId(integer surrogate)
FileEntry(
  id, volume_id, dir_id, name, kind, size_logical, allocated_bytes,
  identity(file_id), nlink, mode/flags(dataless, sparse, compressed, reparse),
  mtime_ns, ctime_ns, btime_ns, clone_group_id?, inode_epoch, scan_generation,
  is_deleted, source_confidence
)
DirectoryEntry(
  id, parent_id, volume_id, path_key?, name, mtime_ns, ctime_ns,
  dev/ino or volume_guid+file_id, flags, scan_generation, is_deleted, manual_skip
)
DirectoryAggregate(dir_id, total_allocated, total_logical, file_count, dir_count,
  direct_bytes, categories[], newest_mtime, computed_generation)
ScanGeneration(id, scope_fingerprint, scanner_version, rule_version, started, completed, status)
ChangeCursor(volume_id, journal_kind[fsevents|usn|none], journal_id, event_id/next_usn, boot_uuid?, valid_range)
DirtyDirectory(dir_id, reason, generation_first_seen)
FileContentCache(id, size, mtime_ns, ctime_ns, ino/file_id, hash_algo, hash, verified_generation)
RuleMatch(rule_id, rule_version, path/object_id, tier, reasons, matched_generation)
CleanupCandidate(candidate_key, rule_id, snapshot_id, reclaimable, shared, action, revalidated_at)
ProtectionDecision(path_key, reason, rule_id, policy_version)
ApplicationIdentity(app_id, platform_source, bundle_id/product_code, install_location, state)
```

关键约束：
- 主键使用 **VolumeGUID + 文件 ID**（macOS `(dev, ino)` + volume UUID；Windows VolumeGUID + FileId），避免设备号重用/重挂载；文件 ID 复用通过 ctime/btime/size/type 组合 + 删除标记/代际处理。
- 重命名/移动 = 同一文件 ID 更新 dir/name（NTFS USN ParentFileReferenceNumber；macOS FSEvents 只给路径需重新 stat）；目录移动通过 rename 事件/目录 inode 变化处理；无法证明时标脏目录重扫。
- 硬链接：一个 FileEntry per inode + path/name 多引列表（或 link table）；空间按 inode 统计一次；跨项目共享也可精确。
- 删除：软删除 + scan_generation；清理前以当前实时身份复核，不信任索引旧值。
- 路径保护/凭证/`.git` 等永远在索引中保留保护标记，敏感路径规则不返回内容。
- 原子提交：单事务按卷/目录批次提交；崩溃后未完成 generation 标 invalid，重新验证 dirty 集合或全量重建；`journal_mode=WAL`, `busy_timeout`, 事务大小有界；避免长时间持有写锁阻塞扫描。
- 数据库迁移：schema_version 表 + 只前进迁移；新版本扫描器/规则版本使对应代际失效，不静默复用旧索引。
- 容量估算（**估算，需要 R9.2 benchmark 校准**）：一条 FileEntry 约 120–200B 列数据 + 路径/索引开销，SQLite 百万文件约 250–500 MB（取决于 name/path 是否单独存、索引数量）。必须做 1M/5M 文件插入与查询 benchmark 再定；不预设新数据库技术（SQLite WAL 先用；若写入吞吐/查询不达标再评估 DuckDB/LMDB 等，需实测对比与迁移评估）。
- 清空/退出机制：按 volume/scope 清空、prune 删除代际（保留最近 N 代）、用户可见索引占用与重置入口、卸载时清理。

## 3. SQLite 可行性判断

| 需求 | 评估 |
|---|---|
| 本地单机、事务、迁移、查询 | SQLite 合适（现有项目已用 rusqlite） |
| 百万级行批量写 | 需 `BEGIN IMMEDIATE` 批量事务 + 预编译语句 + WAL；预计可达数十万行/秒（须实测） |
| 并发读 + 单写 | WAL 支持；扫描写与 UI 读需分连接、短事务；避免现有“整份 JSON 单行覆盖” |
| 递归查询/子树聚合 | 维护 `DirectoryAggregate` 或物化 path；SQLite 递归 CTE 可辅助但不要热路径深递归 |
| 索引大小 | 需 benchmark；可压缩 name 或分卷分库 |
| 全文/规则匹配 | 规则在 Rust 内存/流式应用，不依赖 SQL LIKE 全表 |

**结论**：先用 SQLite（现有依赖）落文件清单 + 聚合表 + 变更 cursor；禁止在无 benchmark 前引入新数据库。

## 4. 与现有模块的复用边界

- `snapshot.rs` 的 `ScanSnapshot`/`SnapshotBuilder` 演进为索引的内存视图/批量写入器：去掉 256 KiB 记录限制（改为可配置；全量文件写入索引，大文件/重复查询直接 SQL/聚合）。
- `disk.rs` 扫描直接产出索引记录（一次遍历），`large`/`dupes` 不再维护独立回退枚举；`dev`/`smart`/`apps` 从索引派生或仅补充平台元数据（cargo metadata、git 状态、应用清单）。
- 现有 `cleanup_scan_snapshots` 展示快照可保留作为兼容缓存，但不再是跨模块真相源。

## 5. 平台映射

| 能力 | macOS | Windows |
|---|---|---|
| 文件身份 | `(st_dev, st_ino)` + volume UUID | VolumeGUID + FileId |
| 全量枚举 | `getattrlistbulk`（name/type/dev/ino/size/alloc/nlink/flags/clone id） | `GetFileInformationByHandleEx(FileIdBothDirectoryInfo)` 或 `FindFirstFileExW` 回退 |
| 变更流 | FSEvents（per-disk stream、persistent event id、`MustScanSubDirs`/drop 标志） | USN Journal（`FSCTL_READ_USN_JOURNAL` + JournalID/NextUsn）或降级重扫 |
| 分配空间 | `st_blocks*512` + clone 检测 | `AllocationSize` + `GetCompressedFileSizeW` + sparse/compressed |
| 保护路径 | POSIX/Unix 保护（现有）+ app bundle | Windows 系统/注册表/服务/ProgramData 等 |

## 6. 实施顺序（R9.2）

1. 建 SQLite schema + migration + 批量写入器；用 100k/1M/5M 合成文件 benchmark 写入吞吐/查询/DB 大小/内存。
2. 将磁盘扫描接入索引写入；large/dupes 从索引查询，去掉直接枚举回退（保留显式“重建索引”）。
3. macOS FSEvents 守护/按需增量（持久 EventID + 卷身份 + 丢失回退全量）；Windows USN 增强模式 + 兼容回退。
4. 增量验证夹具 1–20（见 10 号文档）全部通过后，才能把增量结果标为“已验证”。
