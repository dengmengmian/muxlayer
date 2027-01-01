# 15 Desktop 集成与交互（Batch A.1）

## 变更

- `src/store/cleanupScan.ts`
  - `FullScanState` 增加 `partial`；`finish()` 支持错误码/文案并保留后端 `partial`。
  - 轮询 300ms 小型状态 JSON；维护 `modules` 状态快照。
  - 索引 generation 发布后立即刷新概览；任一模块状态变为 `done` 立即刷新对应页面视图（disk/large/dupes/smart/dev），不等待全部模块完成（R9-045）。
  - `skipped` 模块（无变化复用）在终态统一 `refreshModuleViews()` 以加载后端缓存结果。
  - 取消：请求后仍以后端 state 为准；取消后的迟到结果被 token 隔离。
- `src/lib/cleanupUnifiedApi.ts`：类型扩展 `skipped`、`ScanMetrics`、`scopeFingerprint/watcherUnavailable/watcherError/coverage/cancelRequested`。
- `src/pages/cleanup/OverviewPage.tsx`：`partial` 触发概览刷新并展示“部分内容无法访问，结果可能不完整”提示；扫描中优先展示已找到的可清理大小 / 已发现项目数。
- 保持 R8 导航结构与页面集合不变；未新增技术控制台。

## 未完成

- 真实 Tauri Desktop 启动、GUI 交互、截图与时序测量 **NOT_EXECUTED**。
- 前端仅有 cleanup 相关 11 个测试文件（66 tests）与 `tsc --noEmit` 通过；全量前端测试未跑。
- 没有对超大列表/分页的浏览器性能压测。
