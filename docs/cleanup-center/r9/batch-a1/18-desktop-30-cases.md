# 18 真实 Desktop 30 场景验收状态

**整体：NOT_EXECUTED** —— 本批次在自动化环境中未启动真实 Tauri Desktop GUI 会话，也未进行截图/交互时序采集。以下为逐项状态与后备证据（不得将前端单元测试或编译通过视为真实 Desktop 通过）。

| ID | 场景 | 状态 | 现有后备证据 / 说明 |
|---|---|---|---|
| D01 | 首次打开清理中心 | NOT_EXECUTED | 前端构建/类型检查通过；无 GUI 启动记录 |
| D02 | 无已有索引开始全盘扫描 | NOT_EXECUTED | Tauri unified 测试覆盖索引同步，非 GUI |
| D03 | 点击扫描立即反馈 | NOT_EXECUTED | store 同步置 running；无真实时延测量 |
| D04 | 3 秒内首批真实结果 | NOT_EXECUTED | 设计上模块 done 即刷新；首次全盘索引提交前无中间结果，预计不满足 |
| D05–D09 | 扫描期间切换各模块 | NOT_EXECUTED | 页面独立；无 GUI 操作记录 |
| D10 | 切换页面后任务继续 | NOT_EXECUTED | 任务由 Rust 协调器驱动（代码证据） |
| D11 | 重复点击不启动多个任务 | NOT_EXECUTED | store `state==="running"` 保护 + backend single-flight（测试覆盖同范围复用逻辑未单独加） |
| D12 | 扫描途中取消 | NOT_EXECUTED | 前端 cancel 测试通过；无 GUI 时延 |
| D13 | 取消后立即重扫 | NOT_EXECUTED | backend 等待 cancel 收尾逻辑已实现；未端到端测试 |
| D14 | 部分模块失败准确展示 | NOT_EXECUTED | store partial 测试通过；GUI 未验 |
| D15 | 无权限位置准确展示 | NOT_EXECUTED | coverage partial 测试通过；GUI 未验 |
| D16 | 已有索引重启恢复 | NOT_EXECUTED | Tauri 测试验证从磁盘读取 summary/status |
| D17 | 无变化重新扫描 | NOT_EXECUTED | backend 快速复用路径已实现；真实规模时延未在 GUI 测 |
| D18–D20 | 夹具文件增删/大目录改名增量 | NOT_EXECUTED | 索引层测试覆盖；GUI 未验 |
| D21–D22 | 排除规则新增/移除 | NOT_EXECUTED | 索引/Tauri 测试覆盖排除；GUI 未验 |
| D23 | 旧结果不覆盖新结果 | NOT_EXECUTED | token/job_id 隔离；无 GUI 验证 |
| D24 | 分页/搜索/排序 | NOT_EXECUTED | 索引分页查询基准通过；无 GUI 大列表验证 |
| D25 | 磁盘分析目录展开 | NOT_EXECUTED | 既有 R8 功能未改动 |
| D26 | 单模块重进不触发全盘重扫 | NOT_EXECUTED | 页面读取缓存接口；无 GUI 验证 |
| D27 | 索引不可用安全恢复 | NOT_EXECUTED | 损坏库重建测试通过（索引层）；GUI 未验 |
| D28–D29 | 窗口关闭重开 / 应用退出重启 | NOT_EXECUTED | 游标持久化机制（Batch A）；无 GUI 验证 |
| D30 | 页面结果与后台统计一致 | NOT_EXECUTED | 统一会计与索引摘要测试；无 GUI 对比 |

窗口尺寸/主题/DPI/长路径等视觉与交互要求同样未执行。
