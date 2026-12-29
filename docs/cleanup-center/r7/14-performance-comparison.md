# 性能对比与验证范围

## 1. 历史基线与口径差异

历史 R3–Final：
- Desktop Release：应用刷新 ~8.32s；磁盘扫描 30k ~6.80s；大文件 ~1.31s；重复文件 ~2.00s；磁盘取消响应 ~436ms。
- Core Release 微基准：disk 30k ~106ms；duplicate_scan ~21ms；large ~0.1ms。
- Desktop Debug 历史应用页峰值 RSS 13.8GB、稳态 1–4GB；刷新 8368.5ms。

口径差异：Core 基准直接调用扫描函数于内存/同一 fixture，无 IPC 序列化、无前端渲染/轮询、无 AX 测试工具开销；Desktop 端到端包含 IPC、轮询（磁盘 250ms 起始 + 300ms 轮询）、React 渲染、AX dump（实测 ~200ms/次）。不能直接混为一谈；R7 报告均标明构建模式、数据规模、缓存状态与是否含 AX 开销。

## 2. R7 性能设计改动

- 磁盘：单次 `read_dir` + 单次元数据；移除每目录 dev-marker 预读；挂载表 1.5s TTL 缓存；overview statvfs 8s TTL；查询不再持全局锁、不 clone 整树；结果 Arc + 分页；新扫描开始释放旧结果/共享快照；refresh 取出旧 Arc 避免双树并保留 scope 排除。
- 跨模块：共享快照（≥256 KiB 记录，路径只存于目录级），large/dupes 派生零目录枚举/零元数据 stat；`SnapshotBuilder` 去掉 path_to_dir 重复字符串 HashMap（约 100+MiB 峰值节省，审计后提交）。
- 重复文件：大小分组→首/中/尾 4KiB 采样指纹→完整 SHA-256→1 MiB 缓冲逐字节确认；硬链接独立；执行前复核保留副本；云占位跳过；旧“每次移动 keep 全量重哈希”改为移动前廉价身份检查、变化才重哈希。
- 前端：搜索 debounce 320→120ms；列表分页/筛选；图标 LRU 256。
- 应用：path_size/probe caches、6 workers、图标 88pt 串行有界缓存、mdls 5s TTL。

## 3. 实测数据

### 3.1 应用管理（pre-final Debug `9a6c1efb…`，`R7-MEM-01-DEBUG` 13/13）

| 指标 | 历史 R3–Final Debug | R7 pre-final Debug |
|---|---:|---:|
| 冷启动 | 167.6 MB RSS | 1199.7 ms 至就绪 |
| 应用页主进程峰值 RSS | 13.8 GB | **210.2 MiB** |
| 稳态/结束 RSS | 1–4 GB | **183.5 / 183.9 MiB** |
| 新 WebKit 峰值 | 未归属 | 391.0 MiB |
| 缓存命中刷新 | 8368.5 ms | **514.5 ms 中位**（521.1/496.5/514.5） |

`apps_initial_ms=7570.5ms` 含旧脚本导航固定 sleep（~4s）；脚本已改为点击前开始计时并加 ≤5s 断言，最终候选未重跑。Release 应用页最终未测量（锁屏）。

### 3.2 30k 规模 Desktop Release 首轮（旧 Release 构建，pre-final 工作树）

| 指标 | R3–Final Release | R7 首轮 Release 30k | 目标 |
|---|---:|---:|---:|
| 磁盘分析 30k 端到端 | 6.80 s | **1853 ms** | ≤3000 ms PASS |
| 大文件复用快照 | 1.31 s（直接重扫） | **581 ms** | ≤1000 ms PASS |
| 重复文件复用快照 | 2.00 s | **840 ms** | ≤3000 ms PASS |
| 即时反馈 | — | 原始 250.7 ms（含 50ms 固定 sleep + AX dump ~200ms） | 修正测量并按 AX 基线调整；最终未重跑 |
| 已有快照再次展示 | — | 1388 ms | ≤1000 ms；随后增加 overview 8s 缓存，最终未重跑 |
| 取消延迟 | 436 ms | 首轮脚本按钮标签错误未完成；脚本已修 | 最终未重跑 |

独立审计 G 指出首轮 30k 数据集为 1KiB 小文件（低于 256KiB 快照下限），复用只覆盖 6 个大文件；已修改脚本在 30k fixture 增加 300 个 ≥1MiB（且 ≥256KiB）唯一文件并记录 `snapshot_scale_files=300`，但最终 Release 30k 验收因锁屏未执行。`R7_PERFORMANCE` 因此保持 PARTIAL。

### 3.3 核心与自动化性能/行为

- 核心测试验证 large/dupes 快照复用 `directories_enumerated=0`、`metadata_lookups=0`，结果与直扫一致。
- 取消：JobSlot 取消标志在遍历每 entry、指纹/读写块检查；核心测试取消 partial 保留；真实全盘脚本有取消按钮路径（未在最终候选跑）。
- 真实全盘大文件复用 1.168s、重复复用 367.5s（见 15）。

## 4. 结论

- 30k 磁盘端到端、快照复用大文件/重复文件在旧 Release 构建上实测达到初始目标（1853ms / 581ms / 840ms）。
- 应用内存 13GB 根因在 pre-final Debug 上实测修复（峰值 210.2 MiB，~65× 降低）。
- 最终候选 Release/Debug 因锁屏未重新测量；反馈/再进入/取消与 150k/大重复阈值性能未完成最终验收；不宣称 `PERFORMANCE_ACCEPTANCE_PASS`。
