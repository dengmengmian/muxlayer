# 05 模块迁移状态（Batch A.1）

| 模块 | 统一 Inventory / Index 消费 | 排除规则 | 增量 | 说明 |
|---|---|---|---|---|
| 持久索引 | 原生 inventory 一次枚举；coverage/错误/排除入索引 | 全量 + 增量 + watcher 过滤 + 监视线程 | 事件 diff 生效 | 事实源 |
| 磁盘分析 (disk) | 仍独立 `read_dir` 遍历，未改为 Index 派生 | 是（resolved.exclusions） | 无变化复用；有变化重扫 | **重复基础遍历** |
| 大文件 (large) | 复用 disk 共享 `ScanSnapshot`（无快照时独立扫描并计数 `snapshot_reused=false`） | 是 | 无变化复用 | 二次遍历仅在无快照降级时发生 |
| 重复文件 (dupes) | 同上；候选内容哈希在快照候选上执行 | 是 | 无变化复用；内容变化重算 | 哈希为必要内容确认 |
| 开发项目 (dev) | 仍独立 discovery + inventory sizing；cargo workspace metadata 复用沿用 Batch A | 通过 resolved 注入 exclude 规则 | 无变化复用（`dev_scan_reusable`） | 有变化重扫 |
| 智能清理 (smart) | 规则定向遍历（复用 `summarize_dir_cancellable_fast` 并行 inventory） | `start_smart_scan_scoped` 注入 scope 排除规则 | 无变化复用 | 有变化重扫 |
| Accounting | 索引 `compute_accounting_for_scope` + 模块 `AccountingSummary` 合并 | — | — | 跨模块候选去重仍为基础（未实现全局候选身份合并） |

**未达成的架构目标**：`disk/dev/smart` 未从统一 Inventory/Index 派生；基础枚举倍率仍 >1.2×。原因与后续路径见 `01-production-path-baseline.md`。
