# 基线与当前架构

- 起点：分支 `cleanup-engine-r9` HEAD `6a27ffe`；上一轮最终报告基线（053f299/7d396ba）作为对照；main `4aa588c` 未修改。
- 生产路径：`start_unified_scan` → `run_coordinator` → `sync_index_for_scope`（SQLite 索引 full/incremental）→ `derive_inventory_views`（Disk/共享 ScanSnapshot）→ 五模块（disk/dev/large/dupes/smart）并行/选择性复用 → 发布锁内换代 → 前端状态。
- 本轮接入：FullScanWriter 流式 `ProvisionalPreview` → `UnifiedStatus.provisional`（150ms 节流，运行态可见，完成后清除）；ChangeSet → 项目依赖闭包/规则缓存/指纹缓存；v5 schema（scope_id/WITHOUT ROWID/meta 生成列/稀疏 clone+link 侧表/代表条目/延迟索引）；批处理多行写入；全局候选 adapter + 2 个 IPC 命令；只读 coverage/反向对账工具。
- 仍保持：既有 fileplans 计划/执行/隔离恢复是执行权威；provisional 不进入计划候选；真实用户目录只读。
