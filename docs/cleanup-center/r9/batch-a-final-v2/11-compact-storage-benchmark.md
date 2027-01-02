# 紧凑存储基准（最终证据）

来源：`evidence/storage-benchmarks.json`（clean idle Release，run `r9a3-v2-final-20270102`）。

| 规模 | 构建总 | 写入 | 收尾 | DB 字节 | MiB/M | RSS | 目标 |
|---|---:|---:|---:|---:|---:|---:|---|
| 100k | 444.8ms | 323.9ms | 120.9ms | 14,909,440 | 142.12 | 43.0MiB | PASS |
| 1M | 4,047.9ms | 3,317.4ms | 730.5ms | 151,400,448 | 144.31 | 147.7MiB | PASS |
| 5M | 32,289.0ms | 27,788.2ms | 4,500.8ms | 763,224,064 | 145.50 | 396.5MiB | PASS |

WAL 峰值：100k 1,178,352B；1M 30,224,352B；5M 30,352,072B；无外置快照/场景缓存文件；稳定数据库即主库，staging 行为在事务内并清理。查询：summary 0.010ms、Top100 2.9ms、分页 3.4–5.9ms、身份 0.028ms。结论：INDEX_STORAGE_SIZE/INDEX_BUILD_TARGET PASS；真实大盘索引耗时/内存仍未达标。
