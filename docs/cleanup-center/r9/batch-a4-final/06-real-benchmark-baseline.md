# 真实 Release 基准（A4 Final）

## 测试条件
- 候选：`3583e39`（Release 编译 profile）；Apple M3/8 核/16GiB；`cleanup_r9_a11_final_bench` release 测试二进制。
- 每个扫描使用全新临时 appdata（不改真实用户数据）；真实 HOME/内部盘只读。
- 第一轮由同一次构建的 release 二进制执行；Rounds 2/3 见 24-final-performance.md。真实 HOME/内部盘存在系统自然变化（nosy），严格 no-change 仅以 controlled benchmark 为准。
- 进程统计来自新 `process_summary`（bounded runner 直接子进程）。

## Round 1 摘要（证据：evidence/real-benchmarks-round1.json）
| 数据集 | 轮次 | state | wall ms | index ms | derive disk ms | first_result_ms | 外部进程 | RSS 峰值 KiB |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 真实开发目录 | 1 | partial(permission_denied 2) | 17460 | 9288 | 866 | 25 | 94 | 335072 |
| 真实 HOME | 1 | partial(permission_denied 3) | 56908 | 41107 | 2887 | 31 | 114 | 766288 |
| 真实内部盘 | 1 | partial(permission_denied 291, excluded 1) | 87625 | 67933 | 4273 | 20 | 115 | 1172672 |
| 真实开发目录（自然复扫） | 1 | partial | 39 | 1 | - | - | 0 | 271808 |
| 真实 HOME（自然复扫） | 1 | partial | 8053 | 4940 | 2919 | 7911 | 2 | 1011648 |
| 真实内部盘（自然复扫） | 1 | partial | 24623 | 7826 | 4251 | 12165 | 52 | 1526144 |

> 注：`first_result_ms` 取协调器 metrics 的首次有效业务结果（含索引期间 provisioning 预览/派生）；本轮真实扫描的索引阶段仍占主导。RSS 峰值包含模块缓存与自然复扫期间旧/新对象并存。

## 主要阶段（Round 1 首扫）
- 开发目录（616 projects，65586 dirs/670397 files）：indexing 9288ms + derive_disk 866ms + modules 8138ms（dev 7271、dupes 1845、large 1845、smart 1954，并发重叠）；wall 17460ms。
- HOME（1306 projects，363881 dirs/2387567 files）：indexing 41107ms + derive_disk 2887ms + modules 15750ms（dev 12846、dupes 1876、large 1892、smart 2080）；wall 56908ms。
- 内部盘（1306 projects，746747 dirs/3308414 files）：indexing 67933ms + derive_disk 4273ms + modules 19639ms（dev 15348、dupes 5818、large 1979、smart 2175）；wall 87625ms。

## 与 v2 最近真实基线对比（单轮）
| 指标 | v2 | A4 本轮 Round1 | 目标 | 判定 |
|---|---:|---:|---:|---|
| 开发目录完整扫描 | 18.573s | 17.460s | ≤15s | FAIL（改善） |
| HOME 完整扫描 | 62.860s | 56.908s | ≤45s | FAIL（改善） |
| HOME 索引 | 44.276s | 41.107s | ≤35s | FAIL（改善） |
| 内部盘完整扫描 | 91.157s | 87.625s | ≤60s | FAIL（改善） |
| 内部盘索引 | 69.105s | 67.933s | ≤45s | FAIL（改善） |
| 开发目录子进程 | 110 | 94 | <150 | PASS |
| HOME 子进程 | 206 | 114 | <200 | PASS |
| 内部盘子进程 | 137 | 115 | <200 | PASS |
| HOME 峰值 RSS | 827.6MiB | 748.3MiB | ≤450MiB | FAIL（改善） |
| 内部盘峰值 RSS | 1097.5MiB | 1145.2MiB | ≤500MiB | FAIL（略升） |

## Controlled benchmark（fixture，Release）
- 首扫 wall 1834ms；settled no-change 4ms、0 子进程。
- 单普通文件变化 total 154ms / scan_wall 138ms / 1 子进程（dev/large/dupes 复用）。
- 单项目源文件变化 total 482ms / scan_wall 459ms / 11 子进程，dev 受影响项目重分析（v2 609ms）。
- 单 large 文件变化 total 159ms / scan_wall 145ms / 1 子进程；Large 走对象级增量（见 12-large-object-incremental.md）。

## 3 轮复测
完整 3 轮结果（含中位数/最小值/最大值与受污染轮次说明）见 `24-final-performance.md`；原始脱敏数据见 `evidence/real-benchmarks-rounds.json`。
