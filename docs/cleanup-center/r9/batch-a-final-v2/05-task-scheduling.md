# 任务调度与取消

- 协调器阶段：indexing（含 provisional 发布）→ derive views → 模块（disk/dev/dupes/large/smart）按依赖/变更选择性执行 → 发布；预热 installed apps 在扫描前（当前计入首条结果延迟，约 2.6–2.9s）。
- 取消：cancel flag 贯穿增量/索引/模块；soak 20 次取消全部 `cancelled`，取消调用最大 0–1ms、停止最大 7ms；前端/后端测试通过。
- 任务优先级分层（P0/P1/P2 调度器）未单独实现；当前保留协调器顺序/并行模块与原协调逻辑。结论：TASK_SCHEDULING=PARTIAL。
