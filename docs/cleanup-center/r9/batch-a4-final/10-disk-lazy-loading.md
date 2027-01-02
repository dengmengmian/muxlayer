# F3.1/F3.2 Disk 内存树退役与按需读取

## 状态：NOT_EXECUTED（未完成）
- `derive_inventory_views` 仍在协调器每次扫描时构建完整 `DiskScanSnapshot` 并安装到 DiskCache；Disk 页面仍通过 `diskj::disk_node` 对完整树读取，未切换到 SQLite 目录聚合/分页查询作为生产唯一来源。
- 未实现目录节点级增量补丁；当前磁盘变化后仍整体重建 Disk 树（本轮内部盘 derive 4.27s）。
- 未迁移 SharedScanSnapshot 消费者（Large/Dupes 仍使用派生共享快照；Large 已增加对象级增量更新，但首次仍来自完整快照）。
- 未做生产访问统计证明旧全量派生退出关键路径。

## 现有基础（未在本轮新接入）
- 索引已有 `index_directory_aggregates` 持久目录聚合、`list_children`、`top_directories`、`top_files`、`page_files`、`lookup_identity` 等查询（均为既有 A3 成果）。
- `lookup_large_object`（本轮新增）可按路径从索引取单个文件元数据，但仍依赖重算目录 flags；未扩展为通用懒加载 Disk 视图。
