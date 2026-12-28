# 文档同步记录（Documentation Sync）

> 原则：不只新增 R0.1 补充说明而保留冲突旧设计；受影响 R0 文档已就地修订，旧版原件完整保留在 `evidence/before/r0-docs/`（48 篇修改前快照），差异清单 `evidence/after/r0-doc-changes.json`（48 篇修改）。R0 研究/可行性历史证据保持原文（`research/`、`validation/feasibility-results.md` 加历史注记；`existing-muxlayer-audit.md`、`capability-reuse-matrix.md` 为架构审计事实未改）。

## 1. 已同步修改的 R0 文档（48 篇）

| 文档 | 行数变化 | 主要修订 |
| --- | --- | --- |
| README.md | +3 | R0.1 权威入口提示；Worktree 三级证据/永久保护摘要 |
| 00-executive-summary.md | +3 | 历史说明；R1_READINESS=READY；集成判定修订；Worktree 差异 |
| 01-environment-and-baseline.md | +3 | 指向 R0.1 基线 |
| final-gates.md | +6 | 历史门禁说明；Worktree 证据修订注记 |
| design/ui-specification.md | +10 | R0.1 补充：模块化原型、智能清理未扫描、结果指标、导航名称、文案分层、开发/Rust/Worktree/应用/磁盘/重复/大文件、窄屏抽屉、R1 模式 |
| design/interaction-states.md | +8 | 扫描不确定进度、结果四组、计划快照/复核/重复、隔离冲突、R1 无隔离、键盘焦点 |
| product/product-requirements.md | +11 | 目标/阶段表重写（R1 扩展、R4 智能、R3 应用、R5 磁盘、D5/D6、无 MCP）；Worktree 证据；R0.1 修订记录 |
| product/information-architecture.md | +8 | 4 主页面名称、R1 模式入口、Worktree 无隔离绕过、键盘/窄屏、原型对齐 §7 |
| product/smart-cleanup.md | +2（重写） | 保留 R0 目标形态；日志/临时文件保守识别 R4、未确认不默认、不整目录递归；R1 不交付；流程与默认选择更新 |
| product/developer-cleanup.md | +13 | R1 多根/多项目/批量 UX；默认仅 Rust incremental；锁协议引用；R1 批量清单 |
| product/rust-cleanup.md | +14（重写） | R1 范围表、发现/结构校验、R1 轻量语义、Cargo 锁与并发模型（持锁/缺失替换未验证阻止/证据等级/TOCTOU）、R2 精细、验收与流程 |
| product/git-worktree-cleanup.md | −5（重写） | 三操作分离、.env 永久保护无绕过、三级证据、分组、R1 只读/构建产物、R2 移除、保护场景、流程 |
| product/agent-artifacts.md | 0 | D4/D6 说明；MCP 暂缓 |
| product/application-uninstaller.md | +10 | 阶段 R3；模式表（普通/深度/自定义/残留）；运行中全禁用；官方本体禁用；批量/D9/结果；R0.1 补充节 |
| product/disk-analysis.md | +9 | R0.1 补充：R1 基础页、口径、交互与清理入口、R5 保留、原型测试 |
| product/large-and-duplicate-files.md | +9 | D12 保守规则、原型验证行为、重复每组保留/硬链接/实际释放提示、R5 阶段 |
| product/startup-management.md | +7 | D5 落盘：R6 只读评估、v1 不暴露入口、不删 plist 模拟禁用 |
| product/user-flows.md | −19（重写） | 全流程对齐 R0.1 原型：入口/智能/多项目批量/Rust/Worktree/应用/磁盘/大文件/重复/历史隔离设置/异常负控/R1 边界 |
| architecture/architecture-proposal.md | +9 | R0.1 架构修订：决策、R1 接入、能力边界、契约/数据、权威顺序 |
| architecture/api-and-event-contracts.md | +11 | R0.1 契约：R1 命令/事件子集、不存在契约、计划/执行一致、错误码 |
| architecture/cleanup-execution.md | +9 | 生命周期/状态/指标、R1 直接删除与锁、Worktree 原则、执行所有权/重启 |
| architecture/data-model.md | +11 | R1 Rust/Worktree/Plan/Outcome/Result/History、空间不变量、保护/授权 |
| architecture/disk-accounting.md | +7 | 口径增补与强制一致性、隔离/废纸篓/失败/不可访问/卷变化 |
| architecture/rule-engine.md | +9 | R1 仅 Rust 检测器；R4 日志临时保守规则；规则字段/约束/保护优先 |
| architecture/recovery-design.md | +10（并替换旧行） | D3 直接删除范围；Worktree 无隔离绕过；R1 无隔离流程；隔离/恢复诚实边界 |
| architecture/scanner-design.md | +9 | R1 dev profile；无智能/全盘/索引/daemon；流式/并发/取消/权限/snapshot |
| architecture/platform-abstraction.md | +9 | D11 最小 FFI；R1 平台能力/不做；跨平台边界；不阻塞 async |
| architecture/macos-integration.md | +10 | D7 普通权限；R1 不需要/按需项；D11；权限拒绝撤销；隐私 |
| security/protection-policy.md | −19（重写） | 保护优先级、未知非安全、A 类非免死、永久对象不可绕过、内置表、操作策略矩阵、.env/共享/锁/应用 D9/大文件 D12/隔离区 |
| security/worktree-safety.md | −49（重写） | 威胁模型、三级证据、保护场景、负控门禁、R1/R2 边界、判定伪代码 |
| security/cleanup-risk-matrix.md | +8（并替换旧行） | A 类 R1 仅 incremental；日志临时保守；.env 无隔离绕过；D12/D4/D9；隔离不计释放 |
| security/threat-model.md | +3 | R0.1 增补威胁 10 条（.env、内容证据、隐藏、重复、锁、绕过、权限、恢复、文案） |
| security/filesystem-safety.md | +9 | fd 相对删除/身份、锁并发、符号链接未知、TOCTOU 负控、D11 |
| security/permissions.md | +9（并替换旧行） | R1 扫描范围改开发根；日志/临时移 R4；D7/D11 权限结论 |
| security/application-ownership.md | +10 | D9 默认保护、证据等级（Team ID 不能证明共享专属）、共享容器、官方流程、残留、原型负控 |
| compliance/license-audit.md | 0（替换关键段） | D8：新 crate 私有 UNLICENSED、不声明 MIT、不改根/MeshVia、依赖声明保留 |
| compliance/reuse-decisions.md | +9（替换行） | Worktree 三级证据/R1 范围；R0.1 复用补充：D8/D6/R1 依赖/不调用 wt/原型字体 OFL |
| compliance/dependency-evaluation.md | +8 | R1 实际需要 walkdir/rustix；不需要 plist/toml/blake3/objc2/dialog；门禁 |
| roadmap/implementation-roadmap.md | −121（重写） | R0.1 收敛路线：阶段总览、依赖图、R1 范围/不做/验收、R2–Final、决策影响 |
| roadmap/phase-gates.md | −4（重写） | R0.1 门禁引用；R1 13 项门禁；R2–Final 概要 |
| roadmap/r1-implementation-tasks.md | +38（重写） | T0–T17 覆盖 25 项范围；文件/类型/API/依赖/前置/红测/实现/验收/风险/完成；TDD 顺序、测试命令、门禁 |
| roadmap/risks-and-open-questions.md | −25（重写） | D1–D12 已收敛摘要；开放工程风险 O1–O15（含验证/阶段）；明确延后 |
| validation/negative-controls.md | −27（重写） | 原型负控结果 + R1 保留负控清单 + 门禁 |
| validation/real-world-acceptance.md | −16（重写） | R0.1 原型真实验收 + R1 真实 Cargo/Worktree 验收 + R2–Final 概要 |
| validation/test-strategy.md | +7（并替换 6 级行） | R0.1 原型真实验收；R1 TDD 测试体系；三级证据用例；历史/R4 迁移 |
| validation/performance-plan.md | +7 | 原型大数据 timings、R1 性能验证重点、取消/资源、限制 |
| validation/feasibility-results.md | +3 | 加历史文件注记（未改事实） |
| evidence/evidence-index.md | +3 | 指向 R0.1 证据索引 |

> 说明：变更计数来自 `evidence/after/r0-doc-changes.json`（相对 `evidence/before/r0-docs` 快照的自动比对）；`research/*` 8 篇与 `existing-muxlayer-audit.md`/`capability-reuse-matrix.md` 为历史研究/审计事实未改；无新增 R0 research 文档。

## 2. 新增 R0.1 文档（13 顶层 + 9 validation）

- 顶层：README.md、architecture-corrections.md、baseline.md、decisions.md、document-preservation-plan.md、executive-summary.md、final-gates.md、implementation-roadmap.md、issue-ledger.md、product-design-review.md、prototype-changes.md、r1-readiness.md、security-corrections.md
- validation：accessibility-review.md、browser-environment.md、browser-test-matrix.md、interaction-results.md、large-data-review.md、negative-controls.md、responsive-review.md、selection-consistency.md、visual-review.md
- 证据索引：`evidence/evidence-index.md`

## 3. 权威结论定位（无矛盾核对）

| 主题 | 权威文档（R0.1 修订后） |
| --- | --- |
| 12 项决策 | `decisions.md` + R0 docs 已落盘（risks 文件不再待确认） |
| 产品范围/路线/R1 | `../cleanup-center-r0/roadmap/implementation-roadmap.md`、`r1-implementation-tasks.md`、`product/product-requirements.md`、`product/information-architecture.md` |
| Rust R1 范围/锁并发 | `../cleanup-center-r0/product/rust-cleanup.md` §1/§4、`architecture/cleanup-execution.md` 增补、`security/filesystem-safety.md` 增补 |
| Worktree 证据/保护 | `../cleanup-center-r0/product/git-worktree-cleanup.md`、`security/worktree-safety.md`、`security/protection-policy.md` |
| 智能清理/临时日志 | `../cleanup-center-r0/product/smart-cleanup.md`（R1 不交付；R4 保守） |
| 应用卸载 D9 | `../cleanup-center-r0/product/application-uninstaller.md`、`security/protection-policy.md` |
| 大文件/重复 D12 | `../cleanup-center-r0/product/large-and-duplicate-files.md` |
| 权限/FFI | `../cleanup-center-r0/security/permissions.md`、`architecture/platform-abstraction.md`、`architecture/macos-integration.md` |
| D8 许可 | `../cleanup-center-r0/compliance/license-audit.md`、`compliance/reuse-decisions.md`、`architecture-corrections.md` §7、R1 T1 |
| 界面/交互/原型 | `../cleanup-center-r0/design/ui-specification.md`、`interaction-states.md`、`product/user-flows.md`、`product-design-review.md`、`prototype-changes.md` |

## 4. 尚未同步/限制

- `research/*`（9 篇）与 `evidence/runtime/*` 为 R0 原始源码审计/运行时证据，保留历史原貌，不按 R0.1 重写事实；R0.1 变更仅在设计/安全/实施文档与本目录。
- 3 处法务事项待确认（见风险清单 O13），文档已标注不阻塞。
- 链接检查：活跃文档 85 篇 0 死链（`evidence/before/r0-docs/` 历史快照内部 15 个相对链接不解析，按设计保留）；详见 `validation/regression-results.md` §3。