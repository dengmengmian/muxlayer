# 02 目标架构与当前落点（Batch A.1）

目标链路：`UI → Scan Coordinator → 统一范围/保护 → 复用索引? → 原生并行枚举 → 统一 File Inventory → 持久索引 + 各业务模块派生 → 统一结果/空间计量 → UI`。

本批次落点：
- 已成立：索引作为唯一持久文件事实源；协调器统一生命周期、取消、部分成功与指标；排除规则贯穿；coverage/错误记录；single-flight 与范围隔离。
- 未成立：disk/dev/smart 仍各自派生（未消费统一 Inventory）；变化集合未分发到业务模块；所以“一次全盘发现、所有模块共享结果”只完成了索引与 large/dupes 的快照复用部分。
- 详情见 `01-production-path-baseline.md`、`04-scan-coordinator.md`、`05-module-migration.md`。
