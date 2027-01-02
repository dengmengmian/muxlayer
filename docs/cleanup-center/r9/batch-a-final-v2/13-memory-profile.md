# 内存测量

| 场景 | 峰值 RSS | 目标 | 结果 |
|---|---:|---:|---|
| 100k 合成索引 | 43.0MiB | ≤100MiB | PASS |
| 1M 合成索引 | 147.7MiB | 争取 ≤200MiB | PASS |
| 5M 合成索引 | 396.5MiB | 争取 ≤500MiB | PASS |
| 真实开发目录协调器首扫 | 310.2MiB | 争取 ≤300MiB | FAIL（轻微） |
| 真实 HOME 首扫 | 827.6MiB | 争取 ≤450MiB | FAIL |
| 真实 HOME 自然复扫 | 964.4MiB | — | 高 |
| 真实内部盘首扫 | 1097.5MiB | 争取 ≤500MiB | FAIL |
| 真实内部盘自然复扫 | 1348.9MiB | — | 高 |

- 100k/1M/5M 合成索引目标全过；真实协调器因完整 Disk/Shared 快照、模块缓存（Dev 项目树、dupe/smart结果）、SQLite 读事务与 IPC 序列化中间对象导致峰值超目标；未做 heap 逐对象量化，不伪造精确占比。
- 30 分钟 soak 的 RSS 稳定性以 `evidence/soak.json` 为准（断言前后 1/3 均值增长 <32MiB）；取消/重启/配置/多 scope 循环未发现持续增长。
