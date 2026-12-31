# 03 统一 File Inventory 与 Accounting 数据模型

## Inventory（`muxlayer-cleanup::inventory`）

`InventoryEntry` / `DirScanEntry` 字段：

- 身份：`dev`、`ino`、`ino_hi`（Windows 128-bit）、`identity_known`、`nlink`、`nlink_known`
- 字节：`logical_bytes`、`allocated_bytes`、`allocated_known`（未知分配空间不伪装为 0 已知）
- 时间：`mtime_ns`、`ctime_ns`
- 状态：`flags`、`dataless`、`is_cloud_placeholder()`
- 克隆：`clone_id`、`clone_known`、`clone_ref_count`、`ext_flags`、`is_full_clone_shared()`、`is_maybe_shared()`、`is_sparse()`

能力：
- `walk_inventory` / `walk_inventory_with_sink`：有界并行（≤8），按任务统一并发预算；有界队列表 + 条件变量背压；取消信号跨 worker。
- `walk_inventory_polled`：兼容非 `Sync` 取消回调，主线程轮询并唤醒 worker，不降级串行。
- `scan_directory_native`：单目录原生枚举（增量刷新复用）。
- 统一目录身份去重、错误分类（permission_denied/not_found/other）、统计计数器（bulk_calls、metadata_calls、metadata_backfills、bulk_fallback_dirs、duplicate_dirs_skipped、clone_attrs）。

## Accounting（`muxlayer-cleanup::accounting::AccountingSummary`）

字段与口径：`logical_bytes`、`attributed_bytes`、`allocated_bytes`、`shared_bytes`、`unknown_bytes`、`eligible_bytes`、`recommended_bytes`、`estimated_reclaimable_bytes`、`quarantined_bytes`、`observed_free_space_delta_bytes`、`confidence`（observed/estimated/unknown）、files/dirs/symlinks/hardlinks_deduped/clone_aliases。

- `allocated_bytes`：按 `(dev, ino_hi, ino)` 去重硬链接、按 `(dev, clone_id)` 去重 APFS 全克隆后的物理估算。
- `shared_bytes`：硬链接/全克隆/不确定共享对象涉及的物理字节。
- `unknown_bytes`：分配大小未知或 `EF_MAY_SHARE_BLOCKS` 部分共享（无法精确量化）的字节，永不计入可回收。
- `estimated_reclaimable_bytes`：仅当对象外部引用可证明不存在（硬链接 `occurrences >= nlink`、克隆组 `distinct >= refcount`）才计入；部分共享/未知/外部链接均排除。
- `observed_free_space_delta_bytes`：由执行层在清理前后用 `statvfs` 实测（`available_bytes` / `execute.rs` / `fileplans.rs`），与估算分列，不把后台磁盘活动归因于清理。

## 未完成 / 边界

- 业务层的 eligible/recommended 填充、跨模块统一候选去重仍主要沿用 R8 逻辑，未全部切换到本模型（Batch B/D 继续）。
- APFS 最后一个克隆引用删除后，系统仍可能返回 `EF_SHARES_ALL_BLOCKS` 且 `clone_refcnt=2`（实测 macOS 26 / APFS），因此“最后一份克隆”的可回收估算保守为 0，依赖 `observed_free_space_delta_bytes` 表达真实释放。
- Windows 计量仅编译验证，未真机验证。
