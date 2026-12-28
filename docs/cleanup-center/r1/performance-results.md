# 性能真实测量（2026-12-28，macOS APFS SSD，release 构建临时 harness）

测试工具：`/tmp/muxlayer-cleanup-center-r1-lab/perf-harness`（直接调用核心 `scan()`，release 优化；fixture 均在 lab 内生成，测试后 1M 数据已删除）。`/usr/bin/time -l` 采集最大 RSS。

| 场景 | 文件数 | 项目数 | 首次耗时 | 复测耗时 | 内存峰值（max RSS） | CPU（3 次合计 real/user/sys） |
|---|---|---|---|---|---|---|
| perf10k 单 Rust 项目（100 目录×100 小文件） | 10,002 | 1 | 91.5 ms | 89.3 / 91.8 ms | 14.2 MiB | 0.27s / 0.07s / 0.10s |
| perf100k 单 Rust 项目（1000×100） | 100,002 | 1 | 323.3 ms | 310.1 / 307.9 ms | 14.2 MiB | 0.94s / 0.21s / 0.63s |
| 组合 perf root（10k + 100k + 10×2MB 大文件） | 110,002 | 3 | 390.2 ms（并发1） | 394.7 / 378.8 / 364.0 ms（并发1/4） | 14.2 MiB | 0.78s / 0.18s / 0.48s（并发1） |
| lab root（12 项目 + `_bulk` 20k 文件 + 3 Worktree，真实 git/cargo metadata） | ~20,800 条目 | 12 + 3 WT | 599.1 ms | 548.9 / 535.0 ms | 15.3 MiB | 1.68s / 0.49s / 0.43s |
| perf1m 单 Rust 项目（1000×1000） | 1,000,002 | 1 | 6,276.9 ms | 7,329.1 / 7,216.1 ms | 14.2 MiB | 20.83s / 1.67s / 18.39s（3 次） |

- 扫描结果完整性：上述均 `incomplete=false`、errors=0、项目字节数正确（perf1m = 4,096,008,192 分配字节）。
- 取消响应（100k 文件）：目标 50ms → 55.0/80.1/75.1ms（状态 Cancelled）；目标 150ms → 151.9/155.3ms。
- 取消响应（1M 文件）：目标 500ms → 503.9/505.6ms；目标 2000ms（sizing 阶段）→ 2005.8/2004.9ms；即取消操作在 4–6ms 内被核心观察到，未继续遍历/删除。
- 连续重复扫描：lab root 连续 150 次全部 Completed（`evidence/logs/perf-fd-runs.log`），首末耗时 599ms/532.9ms 无退化；扫描期间每 20ms 采样 `lsof -p`，最大条目数 20（含 stdio/映射库，未观察到句柄增长）。
- 核心 progress 回调调用次数：perf10k 4 次、perf100k 6 次、perf1m 57–70 次（内部约 100ms 节流 + 阶段切换）；Desktop 适配层再用 100ms 时间节流后 emit 事件，不按文件发送 IPC；事件量上限 ≈ 10 次/秒 + start/finish。
- UI 观察：20k/100k 规模扫描在真实 Desktop 秒级完成（截图 `02-scanning.png`、`13-scanning.png`、`34-scan-cancelled.png`）；进度条在未完成时显示 indeterminate/已扫描条目数而非虚假精确百分比。真实 1M 文件 Desktop 扫描未执行（仅核心 harness）；UI 大列表使用分页（100 行/页）。
- 限制/后续优化：扫描为发现遍历 + sizing 两阶段（同一 snapshot 供所有视图，无各视图重复全量扫描）；对 100k 文件耗时约 2× 单次 stat 遍历成本；本次未做融合优化（收益有限且会扩大改动面）。数据来自本机 APFS/arm64，不外推到其他平台/机械盘/网络卷。
- 测试后清理：perf1m fixture 3.8 GB 已删除（耗时 45.1s，`rm -rf` 仅作用于本轮 lab 目录）；perf 其余 fixture 在最终临时清理时删除。
