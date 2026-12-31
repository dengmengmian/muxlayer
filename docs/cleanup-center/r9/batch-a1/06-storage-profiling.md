# 06 SQLite 索引性能剖析（Batch A → A.1）

## 基线成本拆分（100k/1M 实测，release）

- 写入阶段（Batch A 1M 16.5 s）：每条 entry 重新 prepare SQL、7+ 个二级/唯一索引逐行维护、路径解析缓存 65k 满即清空 + 每条路径 `strip_prefix/components` 重新解析、`ON CONFLICT` 更新。
- 收尾阶段（Batch A 1M 1.18 s，5M 18.8 s）：目录聚合全表扫描、Accounting 多趟 SQL（含 partial index 子查询）、单事务提交写 WAL。
- WAL/恢复：单事务 2.09 GB（5M）→ 恢复 46.7 s（其中大页扫描 quick_check 与 WAL 回放叠加）。
- 空间（Batch A 1M 417 MB）：`scope_fingerprint` 文本重复存储于表与多个索引；大量未被查询引用的二级索引。

## A.1 改动与实测（`MUXLAYER_INDEX_PROFILE=1` 阶段计时）

1M `finish` 拆分（优化后）：`aggregates_ms=125`、`deferred_indexes_ms≈1.4–1.7s`、`accounting_ms≈0.4s`。
5M `finish` 总 35.6 s（非线性放大，主要来自 5M 规模延迟索引构建与内存排序/写入抖动；详见 19）。

| 指标 | Batch A 1M | A.1 1M | 变化 |
|---|---:|---:|---:|
| 写入 ms | 16,468.6 | 6,594.9 | -60% |
| 收尾 ms | 1,175.6 | 2,320.5 | +97%（延迟索引一次创建） |
| 写入总耗时 ms | 17,644.2 | 8,915.4 | -49% |
| 数据库字节 | 437.4 MB | 305.8 MB | -30% |
| WAL 峰值 | 436.2 MB | 22.1 MB | -95% |
| 峰值 RSS KiB | 79,168 | 153,664 | +94%（仍 ≈150 MiB/M 边界） |

## 方案比较（真实实现/测量）

| 方案 | 实现状态 | 100k 写入总 | 1M 写入总 | 1M DB | 结论 |
|---|---|---:|---:|---:|---|
| A. Batch A 基线 SQLite | 已实测（Batch A） | 1.74 s | 17.64 s | 437 MB | 基线 |
| B. 优化 SQLite（本批次） | 已实时实测 | 0.80 s | 8.92 s | 306 MB | **采用**；崩溃恢复、空间、WAL、延迟索引均改善 |
| B'. 继续裁剪 partial/entry-kind 索引 | 实测后回退 | — | 9.91 s | 306 MB | Accounting 退化为全表子查询，总耗时更差，未采用 |
| C. 紧凑记录 / 分段文件 / 二进制快照 | 未实现 | — | — | — | 未取得优于方案 B 的实测证据，按原则不引入新存储引擎；列为 A.2 候选 |

## 未达目标与瓶颈

- 每百万条索引空间约 306 MB（目标争取 ≤150MiB）：仍由 `scope_fingerprint` 16B 文本在多表/索引重复、file_objects 多列与时间戳、entry unique 索引占用主导。下一步应做 scope_id 整数化与列压缩（schema v4），本批次未实施以避免在大改中引入正确性风险。
- 1M 写入 8.92 s（目标 ≤8 s，差距 ~11%）；5M 76.4 s（目标 ≤40 s）。5M finish 35.6 s 为最大瓶颈，需结合 schema 压缩和索引构建策略（如列存/顺序键）继续优化。
