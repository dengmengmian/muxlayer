# MuxLayer Cleanup Center R2

R2 在 R1 的统一清理核心上增加了 Rust 深度清理、Git Worktree 安全移除、多语言开发依赖/缓存清理，并完成真实用户开发目录只读价值分析、正式 macOS Tauri Desktop 验收、负控、性能、独立审计和本地 main 集成。

## 文档索引

| 文档 | 内容 |
|---|---|
| [executive-summary.md](executive-summary.md) | 结论、能力矩阵、真实空间统计、清理与恢复、安全、性能、集成摘要 |
| [baseline.md](baseline.md) | R2 基线、R1 集成状态、并行工作保护 |
| [r1-remediation.md](r1-remediation.md) | R1 已披露限制收口（子进程取消、逐项历史、原生目录选择器、可访问性、白名单、竞态、签名） |
| [architecture-and-reuse.md](architecture-and-reuse.md) | 统一扫描/计划/执行/历史模型与 R1 复用边界 |
| [independent-implementation.md](independent-implementation.md) | 自主研发范围、模块清单、未引入第三方清理实现 |
| [dependency-and-license-audit.md](dependency-and-license-audit.md) | 依赖变化、许可证与私有授权边界 |
| [rust.md](rust.md) | Cargo 能力兼容、构建目录/产物分类、四种模式、共享 target、工具链、重新构建、Cargo 全局缓存边界 |
| [worktree.md](worktree.md) | Worktree 发现/身份、合并证据、安全策略、ignored 保护、活跃任务、实际移除、prune、分支保留 |
| [ecosystems.md](ecosystems.md) | Node/npm/pnpm/Yarn、Go、Python/pip/uv、Electron、Swift/Xcode 支持矩阵与真实验收 |
| [security.md](security.md) | 保护策略、文件系统、外部命令、计划完整性、负控、并发、历史恢复 |
| [validation.md](validation.md) | 真实用户只读分析、R1/R2 对比、磁盘口径、Desktop E2E、视觉、性能 |
| [independent-review.md](independent-review.md) | 前后端独立审计发现与修复结果 |
| [issue-ledger.md](issue-ledger.md) | 问题台账（含工具链事件、审计发现、修复与回归） |
| [known-limitations.md](known-limitations.md) | 明确未验证/不支持边界 |
| [final-gates.md](final-gates.md) | 最终门禁逐项判定 |
| [integration.md](integration.md) | 最终候选、本地 main 集成、集成后验收、临时资源清理 |

本目录为脱敏后的可提交文档；真实用户目录明细仅保留在本机忽略目录 `docs/dev/cleanup-center-r2/`，不纳入 Git。
