# Cleanup Center R2.3 — Developer Cleanup Final Closure

本目录是 R2.3 开发者清理最终收口的正式交付文档。原始证据与脱敏前原始快照仅保存在本地忽略目录 `docs/dev/cleanup-center-r2-3/evidence/`，未提交到版本库。

## 文档索引（按主题合并）

| 文档 | 覆盖内容 |
|---|---|
| [executive-summary.md](executive-summary.md) | 结论、关键数字、范围与未关闭事项 |
| [safety-and-ownership.md](safety-and-ownership.md) | 历史遗留复核、构建单元归属、文件系统/计划完整性、Worktree、扫描零副作用、负控、崩溃恢复 |
| [performance-and-resources.md](performance-and-resources.md) | 性能基线/优化/内存/资源测量/百万压力/快照与局部刷新 |
| [space-accounting-and-real-readonly.md](space-accounting-and-real-readonly.md) | 351.05 GiB 对账、空间统计契约、硬链接、大规模真实清理、真实目录只读分析、临时清理 |
| [desktop-e2e.md](desktop-e2e.md) | 正式 Desktop 构建身份、36 场景、视觉/i18n/键盘、跨模块回归、工程检查 |
| [engineering-and-audit.md](engineering-and-audit.md) | 工程检查、独立审计发现与修复、依赖/许可证、独立实现边界 |
| [final-candidate.md](final-candidate.md) | 候选身份、debug/Release 构建、二进制 SHA-256、主线集成、复验范围 |
| [integration.md](integration.md) | F5 本地 main fast-forward 集成记录、源码一致性、合入后测试与冒烟 |
| [final-closure.md](final-closure.md) | F6 主线复验、临时资源/分支/进程清理与最终关闭状态 |
| [final-gates.md](final-gates.md) | 全部最终门禁状态（PASS / DEFERRED_BY_USER / NOT_READY 及依据） |
| [known-limitations.md](known-limitations.md) | 遗留限制与发布边界 |

## 范围

本轮只收口开发者清理（Rust 增量/Profile/构建单元、Worktree、Node/Python/Go/全局缓存）；未开展 R3 卸载/残留、R4 系统垃圾、R5 磁盘分析，不复制第三方清理工具实现。真实开发目录只做只读扫描，所有真实删除仅发生在 `/tmp/muxlayer-cleanup-center-r2-3-*` 隔离实验环境，测试应用使用隔离 HOME 与独立 App Data。
