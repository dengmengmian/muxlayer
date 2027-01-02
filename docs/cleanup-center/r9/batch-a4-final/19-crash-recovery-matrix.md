# F4.7 崩溃恢复 C01–C10

## 本轮回归
- `cleanup_fault_injection_test`：10 passed（数据库只读/触发器写失败/磁盘满模拟/锁竞争/损坏文件/缺失 schema 错误语义、历史中断恢复、文件操作故障不移动或损坏数据、隔离成功但 DB 失败由 reconcile 恢复、恢复/清空崩溃修复）。
- `cleanup_r9_unified_test`：7 passed（含运行时深层损坏隔离与重建、重启恢复、watcher 不可用回退全量）。
- `muxlayer-index` incremental_test 29 passed、index_test 20 passed（既有 staging/generation/迁移/缓存相关回归）。

## 未完成
- 未在 1M/5M 索引上重新执行 C01–C10 全部阶段（staging 创建、1%/25%/50%/90% 写入、二级索引、聚合、发布前、发布后旧版回收、历史回收/checkpoint）与 v5→v6 迁移中断、WAL 损坏、busy、恢复期二次中断等完整矩阵；不把既有局部故障注入等同于 C01–C10 全部通过。
