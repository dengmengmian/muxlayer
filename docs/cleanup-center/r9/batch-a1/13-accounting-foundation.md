# 13 统一空间计量基础（Batch A.1）

- 模型沿用 Batch A `AccountingSummary`：logical/attributed/allocated/shared/unknown/eligible/recommended/estimated_reclaimable/quarantined/observed_free_space_delta/confidence + files/dirs/symlinks/hardlinks_deduped/clone_aliases。
- 索引摘要由 `compute_accounting_for_scope` 在同一事务内计算并落库 `index_accounting`（按 storage_key）；查询摘要直接读取（0.05ms 量级）。
- 本批次涉及：摘要按 storage key 存取；多 root 合并；多 scope 汇总只累加 canonical 根；真实 HOME 只读结果：logical 281.7GB / allocated 217.2GB / shared 26.2GB / unknown 9.8GB / hardlinks_deduped 91,399 / clone_aliases 18,516；整盘：allocated 335.0GB / shared 29.6GB / unknown 10.3GB / files 3.26M。
- 未完成：跨模块候选身份去重（大文件/重复/残留/开发/智能重叠）；eligible/recommended 业务口径统一；完整释放实验矩阵与大规模反向对账（Batch A.2 交付项）。`protected_count` 尚未在扫描层统计。
