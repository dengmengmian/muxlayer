# 基准与开源方案对照（最终）

| 维度 | 开源参照 | 上轮基线 | 本轮最终（`evidence/storage-benchmarks.json`） | 结论 |
|---|---|---|---|---|
| 100k 索引 | dua-cli/ncdu 流式 | — | 444.8ms / 14,909,440B（142.12 MiB/M）/ 43.0MiB RSS | ≤1s PASS |
| 1M 索引空间 | ncdu 变长压缩记录（仅研究） | 305.8MB（≈291.7MiB/M） | 151,400,448B（144.31 MiB/M）/ 4,047.9ms | ≤8s / ≤150 PASS |
| 5M 索引空间 | ncdu 压缩块（未直接引入） | 1,538,428,928B（≈293.3MiB/M） | 763,224,064B（145.50 MiB/M）/ 32,289.0ms / 396.5MiB RSS | ≤40s / ≤150 / ≤500 PASS |
| 首批结果 | diskonaut/2DriveScan 扫描中视图 | HOME 45.16s / 磁盘 75.82s | provisional 流式：受控 2.635–2.739s；真实 2.698–2.871s（后端；Desktop 首帧 BLOCKED） | 后端 PASS；Desktop BLOCKED |
| 重复文件 | Czkawka 采样+缓存 | 每次全量重哈希 | 持久 ContentFingerprint + ctime/identity/algo 失效；单文件变化只重读该对象（测试） | PASS（执行前仍复核） |
| 变化检测 | Watchman/Syncthing | 目录 mtime/FSEvents 提示 | ChangeSet + 索引对照 + 项目/规则/指纹局部复用；不引入常驻服务 | 项目/规则/指纹 PASS；目录/大文件对象级 PARTIAL |

> 外部项目未构建运行，仅固定 commit 源码级机制对照；MuxLayer 数字来自本机同一生产候选的 Release 基准，完整证据与限制见 `evidence/` 与 22-performance-benchmark.md。
