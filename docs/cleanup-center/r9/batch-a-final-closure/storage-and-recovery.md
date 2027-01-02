# SQLite Storage, Crash Matrix and Deep Corruption Recovery

## 1. 存储与构建结果（release，当前候选）

| 规模 | 文件/目录 | writeMs | finishMs | totalMs | DB bytes | 每百万条 | WAL 峰值 | peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 1M | 1,000,499 / 125,136 | 6,386.25 | 1,764.58 | 8,150.83 | 305,819,648 | 305.8 MB (291.7 MiB) | 22.13 MB | 157,664 KiB |
| 5M | 5,002,499 / 625,136 | 40,600.10 | 29,750.89 | 70,350.99 | 1,538,428,928 | 307.7 MB (293.4 MiB) | 22.33 MB | 531,984 KiB |

- 阶段口径：`writeMs` 是条目摄取/分块写入；`finishMs` 是聚合 + 延迟次级索引
  + accounting 计算 + 发布事务；`totalMs = writeMs + finishMs` 两者无包含关系。
  5M 结果较上轮 59.7s+15.96s 的写入/提交时间发生变化（本轮总 70.35s），
  数据库大小从 1.54GB 保持一致，**未达 ≤40s 与 ≤150MiB/M 目标**。
- 查询：1M summary 0.0065ms、top100 3.86ms、分页 8.02ms；5M summary
  0.0068ms、top100 14.27ms、分页（生成器指定偏移/参数）504.57ms > 200ms 目标。
- 本轮未做 schema/体积优化（未删事实、未降低身份或保护强度；没有把未优化
  伪报为通过）。`storage-benchmarks.json` 保留原始字段。

## 2. 真实大规模中断矩阵

工具：`crates/muxlayer-index/src/bin/index_bench.rs --crash-phase`；每个阶段在
独立 checkpoint 基线副本上启动独立子进程，写入到目标进度后 `process::exit(99)`；
父进程断言退出码、重开并验证旧 generation 文件数不变/健康/首个摘要时间。
已执行阶段（1M 与 5M 均执行）：`write_1`、`write_25`、`write_50`、
`write_90`、`staging_complete`（完整 staging 但未 finish，即发布前中断）。

| 阶段（5M） | 目标/生成记录 | entries ingested | open_ms | first summary_ms | full validation_ms | 旧 generation 保留 | staging building generation | DB bytes |
|---|---:|---:|---:|---:|---:|---|---:|---:|
| write_1 | 50,000 / 50,000 | 56,424 | 1.81 | 0.022 | 1.49 | true | 0 | 1,537,740,800 |
| write_25 | 1,250,000 / 1,250,000 | 1,407,024 | 55.81 | 0.024 | 0.80 | true | 1 | 2,241,560,576 |
| write_50 | 2,500,000 / 2,500,000 | 2,813,889 | 1.61 | 0.023 | 2.17 | true | 1 | 2,945,249,280 |
| write_90 | 4,500,000 / 4,500,000 | 5,064,889 | 2.40 | 0.023 | 1.78 | true | 1 | 4,065,329,152 |
| staging_complete | 5,000,000 / 5,000,000 | 5,627,635 | 2.74 | 0.022 | 2.42 | true | 1 | 4,372,267,008 |

- 1M 同阶段也全部通过（exit 99、旧 generation 保留、healthy）；详见
  `evidence/crash-recovery-matrix.json`。
- 5M 写入 90% 中断后旧结果可用：open 2.40ms + 首个摘要 0.023ms，满足 ≤5s
  目标（已提交旧 generation 立即可读；未完成 staging 不可见）。
- **矩阵缺口（必须保留 PARTIAL）**：次级索引创建中断、accounting 聚合中断、
  发布提交边界前后、旧 generation 回收中断、WAL checkpoint 中断未分别注入；
  亦未记录 committed_chunk_records/current_transaction_records（不伪造）。
  独立基准没有 `requested/committed` 内部钩子，只有 ingested/generated/DB/WAL。
- 副作用观察：本矩阵初版在同一个 DB 上连续阶段时，后续阶段 `begin` 清理上阶段
  4.5M staging rows 耗时超过 18 分钟，因此改为独立 checkpoint 副本执行；这暴露
  **大规模 staging 清理/回收成本仍高**，不足以宣称 AF-039 完全通过。

## 3. 运行时深层损坏恢复（R9-050）

实现位置：`crates/muxlayer-index/src/db.rs` + `src-tauri/src/cleanup/{shared,unified}.rs`。

- 准确分类 `SQLITE_CORRUPT/NOTADB` 与 “no such table/column/malformed” 文本；
  仅当确定为损坏时触发恢复，busy/permission/disk-full 等普通错误保持原语义。
- `recover_corrupt_index` 单飞 (`recovering`)；在 `publication_lock` 内丢弃旧
  `index_db`、清空 watcher/snapshot、bump generation；随后将 main/WAL/SHM
  重命名为 `.corrupt-<unix_ms>`（保留最多 3 份）并重建空索引，写入
  `app_data_dir/cleanup/index-recovery.json` 诊断记录；查询/同步返回
  `INDEX_RECOVERED`，不会把损坏结果继续作为有效候选。
- 回归：`cleanup_r9_unified_test::runtime_deep_corruption_is_quarantined_and_index_is_rebuilt`
  实际覆写页 2..17 为 0xA5，观察到 `INDEX_RECOVERED`、`.corrupt-*` 文件与
  recovery JSON，随后重新同步恢复 2 个文件和 children 查询；全部通过。
- 用户历史/隔离区/配置数据库不在索引文件内，不受索引隔离影响。

## 4. 迁移与 WAL

- 现有索引 schema/migration 机制未改；ChangeSet 只新增 API 字段和合并函数，
  不影响持久化表结构。
- WAL 在 1M/5M 构建后 checkpoint(TRUNCATE) 测得 DB 大小；运行期间 WAL 峰值
  22–285MB（真实整盘 284.9MB）。未声称已实现额外 WAL 回收优化。
