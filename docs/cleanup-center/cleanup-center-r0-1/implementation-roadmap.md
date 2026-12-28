# 实施路线（R0.1 摘要，镜像）

> 权威完整版：`../cleanup-center-r0/roadmap/implementation-roadmap.md`（R0.1 已重写）；门禁：`../cleanup-center-r0/roadmap/phase-gates.md`；R1 任务：`../cleanup-center-r0/roadmap/r1-implementation-tasks.md`。本文件为 R0.1 交付入口摘要。

| 阶段 | 目标 | 状态 |
| --- | --- | --- |
| R0 | 七项目源码审计、现有架构审计、设计/原型/可行性 | 完成（历史） |
| **R0.1** | 12 项决策落盘、原型交互修复、安全/架构收敛、真实浏览器验收、双模式原型、评审包 | **完成（本轮）** |
| **R1 开发空间清理基础可用版** | 独立入口；多开发根/多项目发现列表搜索排序筛选占用/多选批量/隐藏已选/底栏/详情；Rust/workspace/自定义 target·build-dir/共享目标保护/候选二进制·未知保护；**Rust incremental 安全清理**（锁协议/计划快照/复核/结果/历史）；Worktree 只读+构建产物清理；基础磁盘占用；历史/设置；真实空间统计；真实临时 Cargo 工程构建→清理→重建验收；负控 | 待开发（READY） |
| R2 专业开发清理 | Worktree 移除（保留分支）/多仓库/Git 集成/失效记录；Rust 精细清理（验证后）；Node/Go/Python/全局缓存；Agent 开发遗留；其他生态；分支删除独立评估 | 未开始 |
| R3 应用卸载 | 发现/关联证据/普通·深度·自定义·批量/残留/个人数据保护/官方流程/系统扩展边界 | 未开始 |
| R4 系统性智能清理 | 应用缓存/保守日志与临时文件/浏览器缓存/安装包/完整智能流程与确认/恢复 | 未开始 |
| R5 完整磁盘分析 | 可视化/下钻/大文件/重复文件/局部刷新/优化分析 | 未开始 |
| R6 启动项 | 只读发现/状态（D5），修改/禁用另评估；v1 不暴露 | 待评估 |
| Final | 完整回归、真实 macOS、安全负控、性能、UI、打包分发、其他模块交叉回归、主线集成、遗留清理 | — |

R1 明确不做：智能清理/应用卸载/隔离区 UI/全盘磁盘·大文件·重复文件/Worktree 移除·删除分支/指纹·deps·build 清理/标准·完整·自定义 Rust 模式/启动项/MCP/占位 Tab。

R1 完成条件：门禁 `R1_PRIVATE_MODULE`、`R1_PRE_VERIFY`、`R1_SCANNER_SAFETY`、`R1_PROJECT_MODEL`、`R1_SELECTION_PLAN`、`R1_RUST_LOCK`、`R1_WORKTREE_READONLY`、`R1_EXECUTION_RESULTS`、`R1_UI_R1_MODE`、`R1_REAL_ACCEPTANCE`、`R1_NEGATIVE_CONTROLS`、`R1_APP_REGRESSION`、`R1_TEMP_CLEANUP` 全部 PASS。