# 目录聚合与按需读取

- `index_directory_aggregates` 持久化每目录 total_allocated/total_logical/file_count/dir_count/direct_bytes/shared_bytes/unknown_bytes/depth；查询 `list_children`/`page_files`/`top_directories`/`top_files` 走 scope_id 索引与主键，分页/Top100 实测 ms 级；列目录不加载全部文件列表。
- 真实内部盘/HOME/开发目录 coverage 使用 `direct_bytes` 做目录直接空间分区（注：direct 汇总对硬链接/克隆按条目归因而非物理去重，不能与 accounting 相加）。
- 未完成：`derive_inventory_views` 仍生成完整 DiskScanSnapshot（HOME 2.9s/内部盘 4.3s；no-change亦然）；目录节点级增量补丁/纯懒加载尚未实现（DIRECTORY_LEVEL_INCREMENTAL=PARTIAL, LAZY_DIRECTORY_LOADING=PARTIAL）。
