# F3.3 目录节点级增量

## 状态：NOT_EXECUTED（未实现）
索引层的目录聚合增量维护（`index_directory_aggregates` 的 `recompute_and_propagate` 等）是既有能力；本轮未实现 Disk/Shared 业务快照的目录节点级增量补丁，也未验证“普通唯一文件变化只更新父目录/祖先聚合而不重建磁盘树”的业务路径。当前 Disk 仍在每次扫描完整派生。
