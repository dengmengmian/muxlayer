# 07 存储方案对照

- **A 基线 SQLite（Batch A）**：单事务、全索引逐行维护、无 staging。数据来自 `docs/cleanup-center/r9/batch-a/06-sqlite-benchmarks.md`。
- **B 优化 SQLite（本批次，唯一生产方案）**：schema v2 索引裁剪 + schema v3 storage_key + 分块提交 + 延迟建索引 + 目录解析快路径 + 快速结构健康检查。完整实测见 `06-storage-profiling.md`、`09-generation-and-recovery.md`、`19-real-performance-benchmarks.md`。
- **C 紧凑/混合存储**：仅做方案分析，未实现、未测量；不在缺少基准的情况下引入新的重量级依赖。

结论：继续保留 SQLite WAL 作为唯一生产存储；B 在 100k 写入、1M 写入、DB 大小、WAL 峰值、崩溃恢复、Top/分页查询上均不劣于 A 且多数显著改善；5M 写入与空间目标仍未达，需要在后续批次做列/整数化 schema 与构建并行化。
