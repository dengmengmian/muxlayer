# SQLite 存储成本分析与紧凑化

- 旧 schema（103f5 前基线）：1M 305.8MB（≈291.7MiB/M）、5M 1,538,428,928B（≈293.3MiB/M），5M 构建约 70.35s。
- 新 v5：`index_storage_keys` 整数 scope_id；`index_file_objects` meta 位打包（identity/kind/nlink_known/allocated_known/dataless/clone_known/refcount/flags/ext_flags 位）→ 虚拟生成列；`rep_dir_id/rep_name` 消除代表条目全表扫；`index_file_clone` 稀疏侧表仅含 clone/maybe-share 行并新增 `link_entries`；entries/aggregates WITHOUT ROWID；删除 generation/volume 冗余列；延迟索引缩减为 scope_allocated + agg_scope_total（allocated 索引去掉 id 列）；multi-row INSERT 分批（2000 行）+ 硬链接前 flush，避免逐行 statement journal。
- 指针/说明：只读覆盖与查询直接使用目录聚合、主键路径解析与 Top100 索引；未导出逐表 page/byte 精确分解，列为剩余分析项。
