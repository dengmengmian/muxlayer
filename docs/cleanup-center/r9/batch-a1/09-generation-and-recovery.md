# 09 分代构建、分块提交与崩溃恢复（Batch A.1）

## 问题根因（Batch A）

- 全量构建在单个 `BEGIN IMMEDIATE` 事务内完成：5M 规模 WAL 峰值 2.09 GB，崩溃恢复 46.7 s。
- 构建开始即 `DELETE` 当前 scope 行，仅在事务回滚时保护旧数据；无法分块提交。
- 启动 `verify_healthy` 对整库执行 `PRAGMA quick_check`，大库每次启动全页扫描。

## 新机制

1. **staging 存储键**：存在有效 generation（active_generation>0）时，重建使用 `"<public>#stg-<ms>-<seq>"` 作为数据键写入，旧数据行与 `index_scopes` 不变；读者继续看到旧快照。
2. **分块提交**：每 100,000 条提交一次（`COMMIT` 后按需 `BEGIN IMMEDIATE`），WAL 自动 checkpoint，实测 5M WAL 峰值 22 MB（与规模无关）。失败/取消只回滚当前块；已提交的 staging 行对查询不可见。
3. **原子发布**（`FullScanWriter::finish` 单事务）：
   - 计算聚合 → 重建被延迟的索引 → 计算 Accounting → 标记 generation completed →
   - 写入 `index_accounting`（data key）→ upsert `index_scopes` 将 `storage_key` 指向 staging、`active_generation` 更新、`root_dir_id` 更新 → cursor（public key）→ **COMMIT**。
   - 单行切换即生效；读者每次查询重新打开只读连接并解析 `data_scope_key`。
4. **延迟回收**：发布提交后按 20,000 行分块删除旧存储键数据（`delete_scope_rows_chunked`，自动提交），不产生大事务；中途崩溃只留下不可见的孤儿行。
5. **崩溃清理**：下次构建 begin 时清理同 scope 的残留 `#stg-` 键与 `status='building'` 的 generation 行（分块）。
6. **空库构建**：首次构建直接使用公开键并在事务内延迟创建二级索引；已有有效 generation 的重建保留索引以保证旧数据查询性能。
7. **崩溃恢复校验**：`verify_healthy` 仅做结构探测；深度校验显式调用 `verify_healthy_deep`。损坏文件在打开阶段（SQLite 报 malformed/not a database）由 `open_or_recover` 移开并重建。

## 实测（`muxlayer-index-bench`，release，合成数据）

| 指标 | Batch A | A.1 | 目标 | 结果 |
|---|---:|---:|---:|---|
| 5M WAL 峰值 | 2.09 GB | 22.3 MB | 治理 | PASS |
| 5M 崩溃恢复 | 46.7 s | 0.57 s | ≤5 s | PASS |
| 1M 崩溃恢复 | 0.75 s | 0.57 s | ≤5 s | PASS |
| 5M 数据库大小 | 2.19 GB | 1.54 GB | ≤150MiB/M（争取） | FAIL（约 307 B/条目） |
| 5M 写入总耗时 | 105.3 s | 76.4 s | ≤40 s | FAIL |

基准中崩溃子进程为已有 scope 的重建路径（staging 分块写入后未提交即 `_exit(99)`）；恢复包含打开、结构校验与旧 generation 摘要读取。已提交旧数据完好（测试断言 files 相等）。

## 限制与风险

- 大型重建同步回收旧行会占用额外时间（基准为首建路径未包含回收）；回收失败只记录日志，孤儿行在下次构建清理。
- 跨 scope 的全局唯一索引/物理去重未做；同一 inode 跨 scope 仍可能分别计入各自 scope 摘要（`canonical_scopes` 仅消除父子重叠）。
- 首建仍单块事务覆盖 100k 条，取消/崩溃回滚最多一个分块。
