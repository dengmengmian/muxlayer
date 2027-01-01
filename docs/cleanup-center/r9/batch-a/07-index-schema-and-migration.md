# 07 SQLite 持久索引 Schema 与迁移

实现：`crates/muxlayer-index`（独立 crate，依赖 `muxlayer-cleanup`；bundled SQLite via rusqlite 0.43 WAL）。

## 表（schema_version = 1）

- `index_meta` / `index_scopes`（scope fingerprint、root_path、volume_id、journal_kind、active_generation、root_dir_id）
- `index_volumes`
- `index_generations`（building → completed；失败/取消不更新 active_generation）
- `index_directories`（scope、volume、parent_id、depth、name BLOB 原生字节/UTF-16LE、identity(hi/lo/known)、mtime/ctime/flags、generation；唯一 `(parent_id,name)` 与部分唯一 `(scope, identity)`）
- `index_file_objects`（对象级：身份、kind、nlink/nlink_known、logical/allocated/allocated_known、mtime/ctime/flags、dataless、clone_id/known/refcount/ext_flags、generation）
- `index_directory_entries`（目录项：dir_id、name BLOB、kind、file_object_id、child_dir_id；唯一 `(dir_id,name)`）
- `index_directory_aggregates`（目录聚合：total_allocated/logical、file_count、dir_count、direct_bytes、shared_bytes、unknown_bytes、depth）
- `index_change_cursors`（volume_id、root_key、journal_kind/id、cursor、cursor_valid_from）
- `index_dirty_directories`
- `index_projects`（预留，Batch A 未用于 dev 派生）
- `index_accounting`（每个 generation 的 AccountingSummary JSON，首页摘要 O(1) 读取）

## 一致性与原子发布

- 单写者：每次 full scan / incremental 使用 `BEGIN IMMEDIATE` 单事务；先写新数据并在同一事务更新 `index_scopes.active_generation`、`index_generations.status=completed`，随后提交。取消/错误/进程崩溃（测试子进程 `_exit`）事务回滚，旧 generation 保持可读。
- 读写并发：WAL；读命令打开只读连接（`IndexDb::open_reader`），写入未提交时读者看到旧快照（测试 `wal_reader_sees_previous_snapshot_while_writer_uncommitted`）。索引查询不会阻塞 UI。
- 损坏恢复：`open_or_recover` 将损坏库（含 -wal/-shm）改名为 `.corrupt*` 并新建；`reset()` 只删除/重建 index_* 表，不动 settings/history/quarantine。
- 迁移：forward-only，`PRAGMA user_version` + `index_meta.schema_version`；打开更高版本直接拒绝；测试覆盖已有业务表在迁移与 reset 后保留。
- 隐私：仅存路径名、身份、字节、时间、标志；不存文件内容/凭据；应用数据目录权限由应用目录控制。
