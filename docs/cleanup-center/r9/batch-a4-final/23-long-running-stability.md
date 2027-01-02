# F6.4 长时间稳定性

## 状态：NOT_EXECUTED（未执行 30 分钟专项长稳）
- 仅运行了既有短回归：`cleanup_r9_final_stability_test`（1 passed，重复无变化/取消循环）、`cleanup_r9_a11_final_test`（4 passed）、`cleanup_r9_a3_streaming_test`（1 passed）。
- 未执行：30 分钟混合运行、无变化扫描 30 次、取消重启 20 次、100 轮随机增量、20 次多 scope/配置切换、≥10,000 事件突发、持续并发 SQLite 查询/大目录分页/选择切换/隔离操作、最终全新完整扫描对账。
- 已有 30 分钟 soak 证据属于 v2 旧候选，不能标记为本轮最终候选通过。
