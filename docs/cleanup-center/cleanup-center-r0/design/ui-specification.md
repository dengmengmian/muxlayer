# UI 设计规范（UI Specification）

> **R0.1 权威补充**：原型已重构为模块化脚本（`data.js`/`model.js`/`ui.js`/`views-dev.js`/`views-other.js`/`app.js`，Geist 字体本地化 `fonts/`，`file://` 可直接打开），并由 R0.1 真实浏览器验收覆盖（Chromium headless；49 张截图位于 `../cleanup-center-r0-1/evidence/screenshots/`）。R0 原 30 张截图保留于 `design/prototype/screenshots/`（历史）。旧行中与 R0.1 冲突处以本块为准：
> - 智能清理未扫描态：**不显示 6 类范围卡片与预估容量**；改为磁盘空间条 + 上次扫描/清理 + 主操作「开始扫描」+ 快捷入口 + 保护/范围说明；未扫描不展示虚构「可清理容量」。
> - 清理结果：分组为 推荐清理 / 需要确认 / 受保护 / 无法访问；完成页指标为 已处理/已删除对象/已隔离对象/已删除文件已知占用（预计释放）/观察到的磁盘可用空间变化/未释放隔离空间/跳过/失败；无隔离区/废纸篓计入已释放；不出现「全部成功」假象。
> - 导航名称（D1）：智能清理 / 应用卸载 / 开发清理 / 磁盘分析 + 工具 历史 / 隔离区 / 设置；原型预览控制（视图 完整产品·R1 实施、状态 正常/部分失败/权限受限/无结果、数据规模、重置）为**原型专用**（虚线「原型预览」区域、设置页底部），不属于正式产品功能。
> - 普通界面使用用户可理解的文案；`flock`/`statfs`/`inode`/`SQLite`/`getattrlist`/`collector`/`Tier A` 等内部术语只出现在技术详情折叠区（开发者页面可保留 target/incremental/Worktree 等目标用户术语）。
> - 开发清理：新增子 tab（项目/Worktree/全局缓存/Agent 遗留）、多选/半选/筛选隐藏已选提示/底栏/项目详情；Worktree 按仓库分组（3 仓库 × 27）；Rust 四模式（完整原型）与 R1 仅轻量；`.env` 永久保护不提供隔离绕过；应用卸载模式切换同步；磁盘矩形图/下钻/清理入口跳转；重复文件每组保留一份/硬链接不算重复；大文件默认不选。
> - 窄窗口（≤1120px）：侧栏收窄 56px；Inspector 为覆盖抽屉且位于顶栏/导航下方（不遮挡导航）；1024×768/1280×800/1440×900/1920×1080 无页面级横向溢出；深色模式对比度 ≥5.1:1（h1 16.36、secondary 7.62、muted 5.51、面板标签 5.1）。
> - R1 实施原型（D10）：仅显示 开发清理（项目/Worktree）、磁盘占用、历史、设置；不出现智能清理、应用卸载、隔离区、全局缓存、Agent 遗留、大文件/重复文件、启动项、占位 Tab 或 Coming Soon。


> 依据：`architecture/existing-muxlayer-audit.md`（Design System 盘点）、`src/index.css` 实际 token、`design/prototype/*`（可打开静态原型，已用 headless Chromium 实际渲染并截图验证：30 张截图见 `design/prototype/screenshots/`）。原则：融入现有 MuxLayer 视觉语言，不重设计整个 MuxLayer，不复制柠檬/Pearcleaner 视觉。

## 1. 设计语言（与 MuxLayer 现有保持一致）

| Token | 值（浅色 / 深色） | 来源 |
| --- | --- | --- |
| 背景 `--bg` | `#ffffff` / `#0f0f11` | `src/index.css` |
| 侧栏 `--sidebar` | `#f3f3f2` / `#050506` | 同上 |
| 卡片 `--card` / 次级 `--card-secondary` | `#ffffff` / `#f6f6f6`；深色 `#18181b` / `#17171a` | 同上 |
| 边框 `--border` / strong | `#ececec` / `#dddddd`；深色 `#1f1f23` / `#2d2d32` | 同上 |
| 文本主/次/弱 | `#171717` / `#5c5c5c` / `#6d6d6d`；深色 `#ededed` / `#a3a3a8` / `#898990` | 同上 |
| Accent（主按钮） | 黑 `#171717` / 白字；深色反色 `#ededed` / `#0f0f11` | 同上 |
| 警示 / 错误 | `#b45309`/`#fff5e8`；`#c62828`/`#fdf0f0`（深色 `#ffb35c`/`#ff6b6b`） | 同上 |
| 字体 | `Geist` + `-apple-system`/`PingFang SC`；等宽 `Geist Mono` | `src/assets/fonts` |
| 字号 | 12/13/15/18/22px（正文 13px/20px；标签 11–12px；页标题 18–22px） | `@theme --text-*` |
| 圆角/阴影 | 8px 控件、12px 弹窗/面板；hairline `0 0 0 1px` + 微阴影；pop 阴影用于弹层 | 同上 |

- 布局：左侧栏 232px（现有 240px 形态；紧凑 56px）+ 顶部 TopBar 48px + 清理子导航 44px + 内容区（主区 + 右侧 Inspector 372px，<1120px 时 Inspector 浮层）。
- 表格：13/12px 紧凑行（padding 7–8px 10px）、hairline 行分隔、hover `--hover`、选中 `--selected`、数字右对齐、`tabular-nums`、路径 `Geist Mono 11–12px` 灰字省略 + title 完整。
- 不新增：卡片堆叠 dashboard、圆角大卡片森林、渐变色块、超过 2 级的页面嵌套、彩色风险标签（除 warn/error/success 语义外保持单色灰度图表）。

## 2. 页面/状态设计清单（覆盖 R0 规格第二十五节 25 项）

> 表中「原型截图」为实际渲染截图文件名（位于 `design/prototype/screenshots/`）。

| # | 页面/状态 | 目的与信息层级 | 核心布局/字段 | 主操作 / 次要 / 高风险 | 状态（空/Loading/Error/权限/不可用） | 键盘/大数据 | 截图 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 清理中心首页（未扫描） | 建立信任 + 一键扫描 | Hero 标题/说明/隐私行；6 类范围卡片（图标/标题/说明/预估）；默认保护 3 行说明 | 主：开始扫描；次：扫描范围与保护规则 | 未配置开发根提示；权限受限提示（可展开） | 首个按钮可 Tab 聚焦；原型 01 | `01-home-idle.png` |
| 2 | 正在扫描 | 进度可感知可取消 | 标题/阶段文案/进度条/4 指标（条目/百分比/候选大小/权限目录）/取消 | 主：取消扫描 | 权限受限时权限目录计数 >0 | 取消按钮始终可达；不要逐文件抖动 | `02-scanning.png` |
| 3 | 扫描完成（结果） | 分组选择 + 理解风险 | Summary strip（最多可释放估算 / 已选 / 扫描条目/用时/口径说明 / 重新扫描 / 清理选中项…）；分组（推荐/需确认）可折叠，组头 checkbox 三态；行（checkbox/名称/标签/原因/路径/大小）；底部 action bar | 主：清理选中项…；次：重新扫描、展开/折叠、逐项勾选；高风险：废纸篓项（单独确认） | 空状态（无结果）；权限 Notice；扫描期间权限失败计数；正在重新扫描时覆盖为 scanning | 200 行分页/虚拟滚动；组 checkbox indeterminate；Space/Enter | `03-scan-results.png`、`07a-permission-home.png`、`21b-dark-results.png` |
| 4 | 清理确认 Dialog | 明确后果 | 分区列表：直接删除（立即释放）/移入隔离区（未释放）/清空废纸篓（不可恢复）；二次复核说明；合计 | 主：执行清理；次：取消；高风险：废纸篓/隔离区提示 | 计划过期 → 提示重新扫描；提交中 locked | Esc 关闭（非提交中） | `04-confirm-dialog.png` |
| 5 | 正在清理 | 逐项进度/可取消 | 进度条、完成项/已释放/失败计数、取消 | 主：取消（说明已删不回滚） | 取消 → 结果「部分完成」 | 事件 100ms 节流 | （流程内状态；同 02 布局） |
| 6 | 清理结果（成功/部分失败） | 真实释放/失败透明 | 状态 Tag、标题、5 指标（实际释放/卷变化/隔离占用/跳过/失败）、逐项结果面板（状态/名称/原因/金额）、按钮（历史/隔离区/完成） | 主：完成；次：历史、隔离区 | 部分失败黄条 + 权限不足样本说明 + 卷差异说明；取消/恢复需处理状态 | 逐项列表分页 | `05-result-success.png`、`06-result-partial.png` |
| 7 | 清理分类详情 | 单类展开（可并入结果页折叠组） | 结果页折叠组展开即分类详情；无独立页面（避免重复） | 同 3 | 同 3 | 同 3 | `03-scan-results.png` |
| 8 | 应用卸载列表 | 浏览/搜索/比较 | 标题/说明/不需要管理员 Tag；子 tab（已安装/残留）；搜索框；表格（应用图标+名+开发者/版本/来源/安装位置/运行点/本体+关联/最近使用/状态 Tag） | 主：点击行 → Inspector；次：搜索、切残留、排序 | 空（无匹配）；权限（关联未知显示 —）；运行中/系统 Tag；截断文本 title | 搜索即时过滤；分页；行 Enter 打开 | `08-apps-list.png` |
| 9 | 应用关联文件详情（Inspector） | 证据可解释 | 头部：图标/名称/bundle id+版本；身份 Tag（来源/运行/官方卸载器）；KV（安装位置/开发者/Team/可确认总占用/待确认共享/系统级）；分组关联列表（checkbox/名称/路径/证据徽标+说明/大小/保留锁）；保护 Notice；底栏统计 + 卸载按钮 | 主：卸载选中项…；次：Finder、保护；高风险：勾选 D 类 | 无关联 → 仅本体；共享 disabled；启发式橙色徽标；运行中禁用；不可读项标注 | Inspector 内滚；分组默认展开；ESC 关闭 | `09-app-inspector.png` |
| 10 | 深度卸载确认 Dialog | 后果和清单 | Warning Notice（移入隔离区未释放/不删钥匙串文档共享）；KV（应用/方式/合计）；选中项清单（分组+证据+大小）；未选保留说明 | 主：移入隔离区并卸载；次：取消 | 运行中阻止；admin 项跳过说明 | wide 720px；滚动 | `10-uninstall-confirm.png` |
| 11 | 开发项目列表 | 找最大占用与可清理 | 页头/说明/按钮；子 tab（项目/Worktree/Agent 遗留）+根目录 chips；4 metric cards；搜索框；表格（项目/类型/可清理/主要产物/最近活动/状态 dot） | 主：行 → Inspector；次：重新扫描、扫描范围 | 未配置根（引导添加）、无匹配、空 | 搜索过滤保持焦点；分页 | `11-dev-projects.png`、`11b-dev-project-inspector.png` |
| 12 | 项目详情 Inspector | 占用构成与事实 | 项目名/路径/Tag/状态；KV；占用构成行（目录/说明/大小/不清理标注）；项目事实（最近构建/构建状态/工具链/target 目录/Worktree）；保护 Notice；底栏 查看 Rust 产物/Finder/保护 | 主：查看 Rust 产物；次：Finder、保护 | 非 Rust 项目隐藏 Rust 按钮；无产物空提示 | 同 9 | `11b-dev-project-inspector.png` |
| 13 | Rust 产物详情 | 模式选择与预计 | 面包屑 + 标题/说明/工具链/构建状态 Tag；target 路径栏；4 模式卡片（轻量推荐/标准/完整/自定义，各带预计大小）；最近构建/口径 Notice；将清理列表（图标/目录/说明/mtime/大小）；始终保护面板（保留/阻塞/需确认/实验性）；底部 action bar | 主：生成清理计划…；次：返回、切换模式、自定义勾选；高风险：完整构建清理 | 正在构建 Tag + Blocked；自定义未选禁用；自定义 target-dir 提示；空 target | 列表按目录；模式卡片 radio 语义 | `12-rust-detail.png` |
| 14 | Git Worktree 管理 | 状态一眼识别 + 选中详情 | 页头/说明；子 tab；筛选 segmented（全部/可清理/被阻止）；安全规则 Notice；表格（Worktree/分支/仓库/状态 tags/占用/最近活动/建议）；Inspector（风险详情） | 主：R1 Inspector 内 仅清理构建产物（R2 增加 移除 Worktree 保留分支；无「隔离 ignored 后移除」入口）；次：查看位置、重新检查、Finder、保护 | 阻止项（未合并/锁定/Detached/ignored）按钮禁用/替换文案；prunable 专用按钮；空仓库/无 Worktree | 状态标签多行显示；表格列固定宽度 | `13-worktrees.png`、`14-worktree-risk-detail.png`、`14b-worktree-remove-dialog.png`、`14c-worktree-prunable.png` |
| 15 | Worktree 风险详情 | 逐字段解释为何不可/可移除 | 头部名称/路径；推荐 Tag/证据 Tag；KV 15 项（仓库/分支/HEAD/主工作树/锁定/Detached/集成判定+证据/未提交/未跟踪/ignored/活动任务/构建产物/总占用/最近活动+免责）；阻止项列表；ignored Notice；未合并提交；保护 Notice；底栏按钮 | 同 14 | 活动任务「未知」Tag；详情文案不写「无任务」 | 同 9 | `14-worktree-risk-detail.png` |
| 16 | 磁盘空间分析 | 定位大目录 | 页头/卷 Tag/可用；子 tab（矩形图/仅列表 + 大文件/重复文件入口）；面包屑 + 扫描此目录；占比条 + 矩形图 + 右侧摘要卡（分配/逻辑/子项/文件系统/clone 提示）；目录表（目录/分配/占比/相对条/Finder/清理入口） | 主：下钻；次：切换视图、返回、Finder、清理入口（跳转） | 空目录；权限 incomplete；网络卷只读 | 每层 ≤200 项；矩形 tooltip；键盘导航 R5 | `15-disk-analysis.png` |
| 17 | 大文件列表 | 发现大文件不误导 | 页头/Tag「默认未勾选」；子 tab + 阈值 segmented；Notice；表格（checkbox/文件+路径/大小/类型/修改时间/标记 Tag） | 主：移入隔离区…；次：阈值、Finder；高风险：隔离 | 无结果（阈值过高）；受保护 disabled；已选 action bar | 分页；checkbox | `16-large-files.png` |
| 18 | 重复文件列表 | 分组保留策略 | 页头/估算可释放 Tag；子 tab；Notice；组 panel（标题/份数/每份大小/可释放上限 Tag；每份 radio 保留/可清理候选 + 路径 + mtime + 备注；iCloud 受保护） | 主：移入隔离区…；次：切换保留副本；高风险：隔离副本 | 无可删除副本 Tag；执行前重校验提示 | 组内 radio（非 checkbox）；组多分页 | `17-duplicates.png` |
| 19 | 启动项管理 | R6 设计占位：只读列表 + 系统设置引导（不进 R1 导航） | （未在原型实现；规范见 `product/startup-management.md`） | — | — | — | 无（DEFER） |
| 20 | 清理计划确认 | 同 4（通用确认 Dialog，各计划类型共用） | 同 4 | 同 4 | 计划过期 | 同 4 | `04-confirm-dialog.png`、`10-uninstall-confirm.png`、`14b-worktree-remove-dialog.png`、`19b-quarantine-purge-dialog.png` |
| 21 | 正在清理 | 同 5 | 同 5 | 同 5 | — | — | — |
| 22 | 清理结果 | 同 6 | 同 6 | 同 6 | 同 6 | 同 6 | `05-result-success.png`、`06-result-partial.png` |
| 23 | 部分失败状态 | 失败项 + 原因 + 未完成项保留 | 结果页黄条 + 逐项（部分成功/跳过/失败）+ 卷差异说明 | 同 6 | 展示 EACCES 样本/构建中跳过/应用运行跳过 | 同 6 | `06-result-partial.png` |
| 24 | 权限不足状态 | 说明边界 | 结果页 Notice + 权限说明 Dialog（受影响目录清单、FDA 说明、管理员项说明、打开系统设置按钮） | 查看受影响目录/关闭/打开系统设置（原型） | 未授权/FDA 未开启 | Dialog wide 滚动 | `07b-permissions-dialog.png`、`20b-settings-permissions.png` |
| 25 | 隔离与恢复 | 诚实占用与恢复 | 页头/占用 Tag（尚未释放）/清空按钮；Notice；表格（项目/类型+状态/原始路径/大小/移入时间/恢复/彻底删除）；空状态 | 主：恢复；次：彻底删除（单独确认）；高风险：清空隔离区 | 空；RestoreConflict；RecoveryRequired 状态 | 分页 | `19-quarantine.png`、`19b-quarantine-purge-dialog.png` |
| 26 | 历史记录 | 可追溯 | 页头/Tag；表格（时间/类型/项数/实际释放/隔离区占用/状态/查看）；Inspector 详情（KV/说明/可恢复内容/口径说明） | 主：查看；次：打开隔离区 | 空；部分完成/取消状态 Tag | 分页 | `18-history.png` |
| 27 | 设置与保护规则 | 保护与范围管理 | 左侧 settings-nav + 右侧 pane：保护规则（内置 + 用户列表 + 开关）、扫描范围（根目录 chips/开关）、隔离区（占用/自动清除 segmented）、权限（FDA 状态/永不提权/无后台常驻/演示状态） | 主：添加保护/根；次：移除用户保护、切换设置 | 无用户保护（仅内置）；只读内置锁 | 设置分组滚动 | `20-settings-protection.png`、`20b-settings-permissions.png` |

其他验证截图：`21-dark-home.png`（深色首页）、`23-narrow-viewport.png`（1024px 宽度：Inspector 浮层、无横向滚动）、`22-dev-agents.png`（Agent 遗留只读页）。

## 3. 组件复用与需要补充的组件

| 需求 | 现有可复用 | 需新增（R1 在 `src/components/ui/`） |
| --- | --- | --- |
| 按钮/图标按钮/分段/开关/标签/提示/字段/设置行 | `Button/IconButton/Segmented/Switch/Tag/Dot/Notice/Field/SettingRow` | 无 |
| 弹窗/确认/菜单/Toast | `Dialog`（wide 680）、`useConfirm`、`Menu/MenuItem`、`toast` | Dialog 需支持 `wide` 变体与分区列表样式（可纯 CSS）；无 |
| 详情面板 | `Inspector/InspectorSection`（372px，ESC 关闭） | `Inspector` 底栏固定区（footer sticky）— 原型用 `.insp-foot`；R1 在现有 Inspector 增加可选 `footer` prop（不破坏原 API） |
| 空状态/加载/失败 | `Blank/Loading/LoadFailed` | 无；统一 Empty 文案规范 |
| 复选框/三态 | **无**（现有仅 Switch/Segmented） | `Checkbox`（含 indeterminate、disabled、a11y `aria-checked=mixed`）— R1 必须 |
| 表格 | 现有页面手写 `<table>` + `.request-list` 样式 | `Table` 原语（列宽/右对齐/行选中/键盘 Enter/分页/虚拟滚动阈值）+ 分组折叠列表 `GroupList` — R1 必须（可先用于清理页，不重构现有页面） |
| 进度 | 无通用进度条（有 spinner/skeleton） | `Progress`（determinate + 文案）— R1 |
| 提示条 | `Notice`（Tone: neutral/live/warn/bad/wait） | 无（权限/隔离/危险提示复用） |
| 目录树/矩形图 | 无 | R5 专用（`Treemap`、`TreeTable`）；R1 不做 |
| 模式卡片/统计条 | 无 | 清理页局部组件（`ModeCard`/`SummaryStrip`/`MetricCards`）— 可放 `src/pages/cleanup/components`，不升为公共 |
| 目录选择 | 无（无 dialog 插件） | `cleanup_pick_folder` 命令 + 前端按钮；R1 |
| 图标 | `lucide-react` | 使用现有图标：`Sparkles`（清理入口）、`Brush/History/Shield/Trash2/Folder/GitBranch/AlertTriangle/Info/Lock/RefreshCw/Search/ChevronRight` 等；不新增图标库 |

## 4. 键盘、无障碍与文案

- 焦点：所有可操作元素可聚焦，`:focus-visible` 2px accent outline（现有全局样式）；Dialog 使用 `useDialogA11y`（焦点圈定 + ESC + 返回焦点）；Inspector ESC 关闭（现有行为）；列表行 `tabIndex=0` + Enter 打开（R1）。
- 风险不单靠颜色：Tag 带文字（「阻止：未合并」「需确认」「受保护」），证据徽标带文字；图表用位置/数值/文字标签。
- 图标按钮必须有 `aria-label`；checkbox 关联标签；progress `role=progressbar` + `aria-valuenow`；Notice `role=alert`（bad）或 `status`。
- 文案：不使用工程术语作为主文案（如不写 `flock EWOULDBLOCK`，写「正在构建，已跳过」）；原因/影响文案走 i18n；路径是可点击的 monospace 辅助信息；系统错误转用户可读原因 + 处理建议（重试/关闭应用/忽略）。
- 时间/大小：`tabular-nums`；`1.24 GB`（GiB 1024 制，需在文档注明口径）；`相对时间` 仅对「最近活动」展示并注明来源 mtime。

## 5. 原型说明与截图证据

- 入口：`design/prototype/index.html`（静态 HTML/CSS/JS，无外部请求，字体相对引用仓库 `src/assets/fonts`；无构建步骤）。本地打开：浏览器直接打开或 `python3 -m http.server` 后访问。
- 交互：顶部分组导航（概览/开发清理/应用/磁盘空间/历史/隔离区/设置）、扫描 → 结果 → 确认 → 执行 → 结果 → 历史全流程、应用 Inspector 勾选与卸载确认、开发项目 Inspector、Rust 模式切换/自定义勾选、Worktree 行选择与移除/ignored 隔离/失效记录对话框、磁盘下钻/矩形图、大文件/重复文件选择、隔离区恢复/清空、历史详情、设置各 pane、深浅色切换、**状态演示下拉（正常/部分失败/权限受限/无结果）**、1024px 窄窗口。
- 验证方式：Playwright（仓库已有 `node_modules/playwright`）headless Chromium 跑 `scripts/shoot.mjs`（保存在 `evidence/runtime/scripts/`）实际渲染；**0 个 pageerror/console error**；`1024px` 视口 `scrollWidth <= innerWidth`（无横向滚动）。截图 30 张在 `design/prototype/screenshots/`；均为示意数据，原型不读取真实磁盘、不执行任何删除。
- 已知原型简化（非缺陷）：数据为静态示意；Treemap 为 slice-and-peel 近似布局而非严格 squarify；部分列表未实现虚拟滚动（数据量小）；未实现键盘方向键遍历矩形；启动项页面未纳入（DEFER）；无真实后端。

## 6. 与正式产品 UI 的衔接

- 新增 `shell.cleanup` i18n 与 Sidebar 图标（`Sparkles`）；`PRIMARY_NAV` 改一行；`App.tsx` 增加懒加载清理路由；`TopBar` 标题映射；`Sidebar` 的 active 判定支持 `/cleanup`（不改其他逻辑）。
- 现有 68 个 vitest + `test-ui-css` 对比度门必须继续通过（R1 门禁）；新增清理页的组件测试（RTL，mock bindings/events）+ `test-ui-css` 覆盖新 CSS 类。
- 不修改现有页面视觉；若通用组件（Dialog wide/Inspector footer/Checkbox/Table）改动，以增量 props/新组件实现，避免触发现有快照/测试回归。