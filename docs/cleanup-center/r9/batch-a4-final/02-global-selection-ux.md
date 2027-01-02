# F1-01 全局候选与页面选择审计

## 审计发现
1. `/cleanup/global` 同时出现在清理侧边子导航，和模块页面并列，容易形成第二套清理入口；全局页本地 `selected` 初始为空，且初始 `refresh()` 不应用后端已保存的 `selectedIds`（导航后选择“看起来丢失”）。
2. `CleanupLayout` 在每次路径变化时调用 `useCleanup.clearSelection()`，Dev 页面选择在跨页面导航后丢失（与“跨页面导航不会丢失选择”冲突）。
3. Smart/Large/Dupes 模块 store 的“清理所选”分别调用模块专用 plan 接口，绕过 `GlobalCandidateSet` 的跨模块 keep/父目录保护/统一去重；Dev 仍走 legacy `PlanDialog`。
4. 页面间仍是各自独立的本地选择集合，没有统一的“已选数量/预计释放/查看已选/取消选择/清理所选”底栏；选中状态不会在 Smart ↔ Large ↔ Dupes ↔ Dev 页面同步。
5. 全局页未展示候选来源模块之外的详情（查看已选/跨模块选择详情）；不过后端 `cleanup_global_candidates_view` 返回 merged candidates + aliases + accounting。

## 本轮已做
- 全局候选页从子导航移除（路由保留为可选汇总入口；R8 导航结构恢复）。
- 全局页每次刷新/初始化都同步 `selected` 为后端返回的 `selectedIds`，保留共享选择。
- 移除 `CleanupLayout` 路由切换清空 Dev 选择的副作用。
- Smart / Large / Dupes 的 `createPlan` 改为调用 `globalPlanCreate`，传入对应模块 alias id：
  - Smart: `smart:<item.id>`
  - Large: `large:<file.id>`
  - Dupes: `dupes:<group.id>:<fnv1a_hex(path)>`（TS 实现与 Rust `util::fnv1a_hex` 字节一致）
  - 后端 `GlobalCandidateSet` 统一执行保护/keep/父目录覆盖/物理对象去重，再走 `create_file_plan` 隔离/恢复/历史管线。
- `R8Fixes.test.tsx` 更新为断言统一 `globalPlanCreate` alias 请求。
- 后端全局计划/选择测试继续通过（`cleanup_r9_global_plan_test` 2 passed）。

## 尚未完成（OPEN）
- 跨模块页面间**选择状态实时同步**（Smart 选中的同一路径在 Large 页面自动勾选；Dev 目录选中后子项显示覆盖；清除父项恢复独立子项；Dupes keep 副本跨页保护）。
- 统一底部操作栏（已选数量/预计释放/查看已选/取消选择/清理所选）与跨模块选择详情面板。
- Dev 旧入口仍使用 legacy `PlanDialog`/`cleanup_plan_create`，尚未接入 `globalPlanCreate`。
- 全局页路由保留但未做独立可见性开关；`/cleanup/global` 不是正常流程必经页面。
- F1-01 的 12 条验收项仅部分有代码支撑，尚无对应真实 Desktop/前端交互测试，门禁状态：PARTIAL / NOT_EXECUTED（跨页同步相关）。
