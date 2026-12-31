# R8.5 已知缺陷核实与修复

| 编号 | 基线核实 | 根因 | 修复 | 回归 |
|---|---|---|---|---|
| BUG-01 大文件分页 offset 被覆盖 | 确认：`LargeFilesPage.applyQuery` 强制 `offset:0` | 查询更新把分页与筛选混为一谈 | 拆分 `applyFilter`（重置 offset）与 `goToOffset`（保留 offset）；真实 Desktop 第 1→2→3 页验证 + `R8Fixes.test.tsx` | 单测 + Desktop |
| BUG-02 概览“重新扫描”只刷新数据 | 确认：旧按钮仅 `loadOverview()` | 缺少统一全盘扫描协调 | 新增 `cleanupScan` 协调器（磁盘→大文件→重复→开发→智能），概览按钮触发真实扫描并展示阶段/取消/失败 | Desktop 扫描结果与 DB 历史/隔离区证据 |
| BUG-03 选择范围不一致/跨页丢失 | 确认：`loadDupesView` 按当前页裁剪选择；大文件新扫描未清 sizes | 选择按页面/视图而非扫描身份管理 | 重复文件按 `scannedAtMs+generation` 识别扫描，跨页保留选择/保留副本，隐藏选择可见，计划携带全部页；大文件新扫描重置选择与大小 Map；Dev 列表跨页/搜索保留并提示隐藏项 | 单测 `R8Fixes` + Desktop 跨页 |
| BUG-04 文件计划结果丢失后回到可确认 | 确认：轮询失败达阈值只置 `executing=false` | 缺少“结果未知”终态 | 新增 `filePlanUnknown`，失败/NOT_FOUND 后禁止再次确认，提供重新获取/查看历史/重新扫描；Dev `PlanDialog` lost 状态新增“重新获取结果” | 单测 |
| BUG-05 旧异步响应覆盖新响应 | 确认：`cleanupR3`/`cleanupDisk` 无请求序号 | 缺少响应归属 | 增加单调序号保护（概览/应用/残留/智能/隔离区/启动项/磁盘状态/节点/大文件/重复文件） | 乱序单测（概览 + 大文件） |
| BUG-06 首次扫描被显示为未扫描 | 确认：概览以 `overview.smartLoaded` 等推断，首次扫描时显示“尚未扫描”卡片 | 状态优先级错误 | 概览改为使用协调器扫描态 → `ScanningView`；未扫描/有结果由真实 module.loaded 判断；取消/失败明确提示 | Desktop 首次扫描 + 取消视图 |
| BUG-07 清理后跨模块刷新依赖弹窗生命周期 | 确认：`FilePlanDialog` 的 `useEffect` 调用 `refreshDiskViews` | 业务一致性耦合 UI | 刷新移至 store 成功分支：概览/隔离区/历史/Dev 快照/智能/残留/应用/大文件/重复/磁盘；弹窗卸载仍刷新 | 单测（无弹窗挂载仍刷新） |
| BUG-08 概览查询拷贝完整智能列表 | 确认：`overview.rs` 调 `smart_view` 克隆全部 SmartItem；前端 20s 轮询 | 复用展示 View 而非摘要接口 | 新增 `smart_api::smart_summary`（锁内统计不克隆 items）；移除概览定时轮询 | 编译 + 代码审查；未做微基准（见性能说明） |
| BUG-09 未扫描/无结果/失败/取消混淆 | 确认：多页混用空状态 | 状态派生分散 | 统一 `useSnapshotReadiness`/scan state：未扫描→空状态；扫描中→扫描页/扫描条；失败/取消→对应提示；部分完成→部分访问提示；stale→过期条 | 各页状态分支 + Desktop |
| BUG-10 实际释放空间语义 | 部分确认：历史/结果已区分 freed/quarantined，但概览/隔离区文案与统计有混用风险 | 口径未集中 | 统一口径：隔离区/推荐弹窗/历史/结果明确“移入隔离区未释放”，概览推荐仅含可安全默认项；大文件/重复不计入推荐 | Desktop 清理结果 + 文案审查 |
