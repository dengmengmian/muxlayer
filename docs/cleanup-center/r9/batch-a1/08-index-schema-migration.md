# 08 索引 Schema 与迁移（v1 → v2 → v3）

- `SCHEMA_VERSION = 3`（原 1）；仅支持向前迁移，高于当前版本拒绝打开。
- v1 → v2：删除 10 个未使用/被左前缀覆盖的二级索引（`RETIRED_INDEXES`）：
  `idx_index_dir_scope/generation/depth`、`idx_index_file_scope/logical/allocated/generation`、
  `idx_index_entry_kind`、`idx_index_agg_total`、`idx_index_entry_scope_kind`。
  保留：`dir(parent_name unique, identity unique)`、`file(identity unique)`、`entry(dir_id+name unique, file_object_id, child_dir_id)`、
  `agg(scope,total_allocated,dir_id)`、`file(scope,allocated DESC,id)`、两个 partial 索引（hardlink / full clone，供 Accounting 使用）。
- v2 → v3：`index_scopes.storage_key TEXT NOT NULL DEFAULT ''`（幂等列检查后 ALTER）。
  - 数据表仍以 `scope_fingerprint` 列存“存储键”；查询入口用 `query::data_scope_key` 将公开 fingerprint 解析为当前存储键。
  - 空 `storage_key` 表示行直接位于公开 fingerprint 下（兼容旧库与首次构建）。
- 迁移只操作 `index_*` 表；`cleanup_settings` / `cleanup_history` 等业务表不受影响（测试 `migration_preserves_unrelated_tables_and_reset_only_clears_index`）。
- `reset_index_tables` 仅删除并重建索引表。
- `verify_healthy` 改为 O(1) 结构检查（version、索引表数量、index_scopes/index_generations 可读）；`verify_healthy_deep` 保留 `PRAGMA quick_check` 全量校验。
- 测试覆盖：14 个索引集成测试（含迁移、崩溃回滚、staging 发布与回收、排除、coverage）。
