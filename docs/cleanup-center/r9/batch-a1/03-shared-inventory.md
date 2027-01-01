# 03 共享 File Inventory / 持久索引数据模型

- 原生枚举：macOS `getattrlistbulk` 并行有界（`crates/muxlayer-cleanup/src/inventory`），记录 name/kind/dev/ino(128-bit)/identity_known/nlink(nlink_known)/logical/allocated(allocated_known)/mtime/ctime/flags/dataless/clone_id/clone_known/clone_ref_count/ext_flags；未知值不伪造（`identity_known=false`、`nlink_known=false`、`allocated_known=false`）。
- 持久模型（`crates/muxlayer-index`）：`index_directories`（父链、身份、时间、flags）、`index_file_objects`（文件对象去重、链接/克隆/稀疏/宽时间）、`index_directory_entries`（目录项命名与对象/子目录映射）、`index_directory_aggregates`（递归聚合）、`index_accounting`（摘要 JSON）、`index_generations`（含 `coverage_json`、`stats_json`）、`index_scopes`（公开 fingerprint + `storage_key` + active_generation）、`index_change_cursors`、`index_volumes`、`index_projects`。
- 增量变化：dirty 目录 → 原生单目录枚举 → 与库存条目 diff → 对象/条目/目录/聚合/Accounting 更新 → 新 generation 原子提交。
- 本批次变更：schema v2/v3、staging 存储键、coverage 记录、错误分类；详见 `08`、`09`、`12`。
- 限制：目录/dev/smart 模块尚未消费该 Inventory；跨模块候选物理去重未实现。
