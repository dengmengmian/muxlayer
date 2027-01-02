# A4 Final Closure — 执行台账

- 本轮开始分支实际状态：仓库位于 `main` `7440a69`（`0d4bc71` 已合入），worktree clean；提示词所述 `cleanup-r9-a4` 分支已不存在。为遵守“不得修改 main / 在专项分支提交”，从 `7440a69` 创建本地分支 `cleanup-r9-a4`；`main` 保持 `7440a69` 未改。
- 代码候选：`3583e39d0d6c966345a13adb4366c92bf7dd66e4`（tree `eb890f538a4be835ebba2a028231c82437b83a48`）
- Run ID：`r9a4-final-20270102`

## 阶段状态

| 阶段 | 状态 | 已完成 | 未完成/证据缺口 |
|---|---|---|---|
| A4-F1 新增问题与生产链路复审 | PARTIAL | F1-02 轻量应用证据分层与按需富化；F1-03 统一外部进程结构化记录 + 扫描路径去 codesign/mdls/证据树读取；F1-04 Cargo 夹具隔离修复（`rust_profile_test` 5/5 通过）；F1-01 旧模块计划路由统一、全局页降级为可选、跨路由保留 Dev 选择、全局页回填已保存选择 | F1-01 跨模块共享选择底栏/页面勾选同步/查看已选/Dev 统一计划未完成；F1-02 前端可见行富化无组件级单测；F1-03 大进程数历史 134 未完全复现与逐项目失效链未完整输出 |
| A4-F2 真实性能/内存/空间 | PARTIAL | Release 真实开发目录/HOME/内部盘各 3 轮（另含 controlled、no-change）；真实进程统计与阶段耗时；RSS 峰值 | B01–B12 消融未执行；heap profile 未执行；真实业务 eligible/recommended/selected 数字未计算 |
| A4-F3 引擎性能与对象级增量 | PARTIAL | Large 对象级增量（索引按路径查询 + 计数器 + 单测/集成测试与 fresh full 对账）；Cargo metadata 与 git ls-files 缓存；cargo version 缓存 | Disk 完整内存树退役/按需分页生产接入未完成；Workspace/Repository/Worktree/Asset 完整依赖图未完成；dev 普通文件变化仍会重分析受影响项目 |
| A4-F4 完整性与可靠性 | PARTIAL | 既有 cleanup/index 崩溃/物理测试全部回归通过；A4 全局计划物理链路回归通过 | 三次独立扫描对账未执行；Top100 十类未生成；P21/P22/P24/P26/P27 未做；C01–C10 全阶段矩阵未重跑 |
| A4-F5 Desktop 与跨平台 | PARTIAL | `muxlayer-cleanup` Windows cross-check PASS；`muxlayer-index` Windows 明确阻塞（缺 MSVC SDK `stdlib.h`）；桌面锁定状态已确认 | D01–D40/D41–D55 未执行（`CGSSessionScreenIsLocked=Yes`）；Windows Tauri/原生运行时 BLOCKED；frontend 全量 vitest 待最终结果 |
| A4-F6 最终验收/独立复审 | PARTIAL | 统一候选代码提交、自动测试、真实基准、证据落盘 | 独立复审未安排；长稳 30 分钟未执行；最终门禁多数 PARTIAL/NOT_EXECUTED |

## 当前未关闭问题（详见 26-issue-register.md）
- P1：Disk 完整树未退役；真实内存/首次扫描仍超目标；真实清理空间业务数字未产出；三次对账/Top100 未执行；Desktop/Windows 原生验收受阻；独立复审未执行；B01–B12/heap 未执行。
- P2：跨模块共享选择 UI 未贯通；Large 增量回退条件仍较多（目录/硬链接/占位文件/截断）；自然复扫内部盘仍有 52 子进程且 24.6s；F1-01 旧 Dev 入口仍走 legacy PlanDialog；前端可见行富化缺交互测试。
