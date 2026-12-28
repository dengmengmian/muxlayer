# 阶段门禁（R0.1）

> R0 原 `final-gates.md` 为历史审计门禁；本文件定义 R0.1 之后的正式阶段门禁。状态只允许 PASS / PARTIAL / FAIL / BLOCKED / NOT_APPLICABLE。

## 1. 通用规则

- 每个阶段必须能独立验收，不把正确性/安全问题推到「后续阶段验证」。
- 任一阶段门禁未达 → 不进入下一阶段（可按依赖并行准备，不暴露未完成 UI）。
- 不得把必测项填为 NOT_APPLICABLE；测试失败/未跑必须如实记录。
- 每个修复必须先有可复现失败测试（TDD），保留失败证据后修复，再全量回归。

## 2. R0.1 门禁（本轮）

见 `docs/dev/cleanup-center-r0-1/final-gates.md`（33 项：决策落盘、Rust 选择修复、选择一致性、保护策略与 `.env` 保护、Rust/Worktree 安全设计修订、IA、批量 UX、各原型、空间统计、结果/历史一致、文案分层、R1 原型、完整原型、真实浏览器交互与负控、视觉/响应式/深色/可访问性/大数据、资源与 Console、文档同步、R1 任务、评审 ZIP、工作区完整性、临时清理）。

## 3. R1 门禁（开发空间清理基础可用版）

| Gate | 标准 | 证据 |
| --- | --- | --- |
| R1_PRIVATE_MODULE | `crates/muxlayer-cleanup` 为本仓库私有 crate（`publish = false`、`license = "UNLICENSED"`，继承 `unsafe_code = "forbid"`）；未改根/MeshVia 许可；未新增未审计依赖（仅锁内 walkdir2/rustix1/plist? 不用于 R1；toml 仅若需要） | Cargo.toml 审查 + `cargo tree --locked` diff（提交前测试） |
| R1_PRE_VERIFY | T1 Cargo 锁、T2 incremental 结构、T3 持锁删除+重建、T4 自定义 target/build-dir、T5 TOCTOU 身份变化全部通过；失败则缩小范围重评审，不降安全标准 | `validation/` 真实临时目录证据 |
| R1_SCANNER_SAFETY | 多开发根限定；symlink 不跟随；可访问边界与权限不足如实展示；取消、进度、并发限制；未知/构建中保守 | 单元/集成/真实浏览器 E2E |
| R1_PROJECT_MODEL | 多项目发现/workspace 去重/自定义 target 与 build-dir/共享 target 保护/未知候选二进制保护；项目列表搜索/排序/筛选/隐藏已选/半选/批量保护/底栏不遮最后一行；空间口径一致（无重复统计） | 单测 + E2E + 数据一致性校验 |
| R1_SELECTION_PLAN | 统一选择→计划快照→确认→复核→执行→结果→历史；零选择禁用；计划不扩大；复核仅跳过/缩小；重复点击不重复执行；取消无记录 | 真浏览器负控用例全 PASS |
| R1_RUST_LOCK | 持锁覆盖删除；锁缺失/替换/版本未验证/共享 target/构建中/未知→阻止；不同 profile/target/build-dir 分别处理；计划过期失效 | T1–T5 + 自动化用例 |
| R1_WORKTREE_READONLY | 多仓库分组；只读状态/占用/合并证据等级（明确已集成 vs 疑似 vs 未集成/未知）；`.env` 等受保护文件阻止移除且无隔离/移动/复制/删除绕过；外部 Agent 不冒充空闲；R1 无移除/prune/删分支 | 真实临时 Git 仓库 + E2E + 负控 |
| R1_EXECUTION_RESULTS | 直接删除仅限经校验 Rust incremental；部分失败/跳过/取消/权限不足/失败原因如实；不计数未完成；观察到卷变化仅对照；结果/历史/列表数据刷新一致 | 真实 Cargo 项目验收 + E2E |
| R1_UI_R1_MODE | 仅暴露 R1 已实现能力：开发清理/磁盘占用/历史/设置；无智能清理/应用卸载/隔离区/占位 Tab/Coming Soon/死按钮 | 真浏览器 E2E + 截图 |
| R1_REAL_ACCEPTANCE | 独立临时真实 Cargo 项目（普通/workspace/自定义 target/build-dir/多 profile/共享 target/多 Worktree/正在构建/未知/未知文件/候选二进制/全保护/空）完成 构建→清理→重新构建；不触碰真实用户项目 | `validation/real-world-acceptance.md` 执行记录 |
| R1_NEGATIVE_CONTROLS | 全部安全负控通过；任何应保护对象被选中/进入计划/被删除 = FAIL | 测试结果 + 截图 |
| R1_APP_REGRESSION | `cargo test` / `cargo clippy` / 前端 `pnpm` 检查；模型网关/Agent 网关/网络中心/MeshVia 未受影响（交叉回归） | CI/本地日志 |
| R1_TEMP_CLEANUP | 所有临时目录/仓库/构建产物证明由本轮创建并清理；工作区无遗留 | 清理记录 |

## 4. R2–Final 门禁（概要）

- R2：Worktree 安全移除（真实 Git 仓库负控：未合并/脏/`.env`/疑似/未知/活跃/锁定/Detached/注册异常/外置盘/子模块/目录变化全部阻止；移除后分支 ref 保留；不使用 --force）；Rust 精细清理需真实验证重建正确性/增量成本后逐项开放；Node/Go/Python 等各自真实项目验收；Agent 数据保护负控。
- R3：应用发现/关联证据（精确/强/启发式分级）；普通/深度/自定义/批量卸载；个人数据默认保护；共享容器不重复删；官方卸载流程；结果不夸大；真实测试 App Bundle（可丢弃、授权后）。
- R4：智能清理保守规则（含日志/临时文件归属验证与负控）；A 类默认策略；隔离区恢复/冲突/清空统计一致；权限不足展示。
- R5：磁盘分析口径准确、下钻/面包屑/大文件/重复文件（每组保留一份、硬链接不算重复、APFS 不确定标注）；清理入口跳转不直接删。
- R6：启动项只读与系统机制评估；写操作另立项。
- Final：全功能验收、真实 macOS 环境、数据安全负控、性能、UI、打包分发、其他模块交叉回归、主线集成条件、遗留清理。