# 信息架构（Information Architecture）

> 依据：`architecture/existing-muxlayer-audit.md`（PRIMARY_NAV 7 项、NetworkCenter 顶部分组 tab 范式）、`design/prototype/*`（已实现的原型）。

## 1. 入口决策：独立一级导航「清理」

| 方案 | 优点 | 缺点 | 结论 |
| --- | --- | --- | --- |
| 独立一级导航（`PRIMARY_NAV` 增加「清理」，路由 `/cleanup`） | 高频工具（磁盘满了第一反应）1 次点击可达；与现有「网络」并列形成 MuxLayer 两大系统能力；可用命令面板/深链 | 侧栏多一项（现有 7→8 项，仍在合理范围） | **推荐** |
| 放在设置/系统工具下 | 不占导航 | 高频功能被埋；需要 2 层；清理是任务型工作区不是设置 | ❌ |
| 独立窗口/独立 App | 空间大 | 新增窗口管理/权限/入口成本；与现有单窗口桌面体验割裂；违背「Desktop 内完成」 | ❌ |
| 缩到「会话/Provider」某页签下 | — | 语义不符 | ❌ |

**最终**：`PRIMARY_NAV` 在「扩展」与「网络」之间插入 `{ to: "/cleanup", labelKey: "shell.cleanup", icon: Sparkles }`（或 lucide `Paintbrush`/`BrushCleaning`；原型用 sparkles 风格，R1 实现选用 lucide 现有可用图标 `Sparkles`）。TopBar title 显示「清理」；路由懒加载 `src/pages/cleanup/*`；`LEGACY_ROUTES` 不需要（全新入口）。

## 2. 导航层级（R0.1）：4 个主页面 + 3 个工具入口（收敛为 7 个顶层视图，不做 10 个独立页面）

```
侧栏：清理 /cleanup ─┐
                     ├─ 清理中心 · 顶部 tab（类似 NetworkCenter）
                     │    ├─ 智能清理（未扫描/扫描中/结果/执行中/结果）                /cleanup
                     │    ├─ 开发清理                                        /cleanup/dev
                     │    │    ├─ 项目（列表 + 右侧项目详情 Inspector）
                     │    │    ├─ Rust 产物详情（选中项目）                    /cleanup/dev/rust
                     │    │    ├─ Worktree（列表 + 风险详情 Inspector）        /cleanup/dev/worktrees
                     │    │    └─ Agent 遗留（只读提示）                        /cleanup/dev/agents
                     │    ├─ 应用卸载                                       /cleanup/apps
                     │    │    ├─ 已安装应用（+ 关联文件详情 Inspector / 卸载确认 Dialog）
                     │    │    └─ 已卸载残留（子 tab）
                     │    └─ 磁盘分析                                        /cleanup/disk
                     │         ├─ 磁盘分析（矩形图/列表 + 面包屑下钻）          /cleanup/disk
                     │         ├─ 大文件                                      /cleanup/disk/large
                     │         └─ 重复文件                                    /cleanup/disk/duplicates
                     └─ 工具入口（顶部 tab 右侧）
                          ├─ 历史   /cleanup/history
                          ├─ 隔离区 /cleanup/quarantine（badge 条数）
                          └─ 设置   /cleanup/settings（保护规则/扫描范围/隔离区/权限）
```

**为什么不是 10 个主页面**（R0 规格第九节 10 项能力的收敛）：
- 4 个主页面：**智能清理 / 应用卸载 / 开发清理 / 磁盘分析**（R0.1 D1/§11）；开发清理内含 项目/Rust 构建产物/Worktree/全局缓存/Agent 遗留；磁盘分析内含 空间分析/大文件/重复文件；工具入口：历史/隔离区/设置。
- **R1 实施模式（D10）**：只暴露 R1 已实现的入口 —— 开发清理（项目 / Worktree）、磁盘占用（基础）、历史、设置。智能清理、全局缓存、Agent 遗留、应用卸载、隔离区、完整磁盘分析/大文件/重复文件、启动项在 R1 **不显示、不占位、不 Coming Soon**；完整产品原型用于评审最终方向。
- 启动项管理：R6 再评估，若纳入则挂在「应用」下（与后台服务同域），**R1–R5 不出现入口**，避免空壳导航；
- 清理历史/隔离区/设置是跨场景工具，放顶栏右侧（常驻可达、不抢主工作区）。避免页面重复（残留不单独成页、Rust 不单独占主 tab 但有自己的详情页与深链）。

## 3. 信息架构图

```mermaid
flowchart LR
  Nav["侧栏：清理"] --> Tabs{"清理中心顶部 tab"}
  Tabs --> Overview["智能清理"]
  Tabs --> Dev["开发清理"]
  Tabs --> Apps["应用卸载"]
  Tabs --> Disk["磁盘分析"]
  Tabs --> Util["历史 · 隔离区 · 设置"]
  Dev --> DevProj["项目列表 → 项目详情 Inspector"]
  DevProj --> Rust["Rust 产物详情（模式/目录/保护）"]
  Dev --> WT["Worktree 列表 → 风险详情 Inspector"]
  Dev --> Agent["Agent 遗留（只读）"]
  Apps --> AppInstalled["已安装应用 → 关联文件 Inspector → 卸载确认"]
  Apps --> AppLeft["已卸载残留"]
  Disk --> DiskAnalyze["磁盘分析（矩形图 + 列表 + 下钻）"]
  Disk --> Large["大文件"]
  Disk --> Dup["重复文件"]
  Util --> Hist["历史 → 详情 Inspector"]
  Util --> Quar["隔离区 → 恢复 / 清空"]
  Util --> Settings["设置与保护规则"]
  Overview -.清理确认 Dialog / 结果.-> Overview
```

## 4. 路由表（前端 `src/app/routes.ts` 常量 + `App.tsx` 懒加载路由）

| 路由 | 组件（建议文件） | TopBar 标题 | 侧栏/顶部 tab 高亮 |
| --- | --- | --- | --- |
| `/cleanup` | `SmartCleanupPage` | 清理 | 智能清理 |
| `/cleanup/dev` | `DevCleanupPage`（内含项目列表+Inspector） | 开发清理 | 开发清理 |
| `/cleanup/dev/rust`（`?project=` 可选） | `RustCleanupView`（开发清理内详情） | Rust 构建产物 | 开发清理 |
| `/cleanup/dev/worktrees`（`?wt=` 选中） | `WorktreePage` | Git Worktree | 开发清理 |
| `/cleanup/dev/agents` | `AgentArtifactsView` | Agent 遗留 | 开发清理 |
| `/cleanup/apps`（`?tab=leftovers&app=`） | `AppsPage` | 应用卸载 | 应用卸载 |
| `/cleanup/disk`（`?path=` 下钻） | `DiskAnalysisPage` | 磁盘分析 | 磁盘分析 |
| `/cleanup/disk/large` | `LargeFilesPage` | 大文件 | 磁盘分析 |
| `/cleanup/disk/duplicates` | `DuplicateFilesPage` | 重复文件 | 磁盘分析 |
| `/cleanup/history`（`?id=`） | `CleanupHistoryPage` | 清理历史 | 历史（工具） |
| `/cleanup/quarantine` | `QuarantinePage` | 隔离区 | 隔离区（工具） |
| `/cleanup/settings`（`?tab=`） | `CleanupSettingsPage` | 设置 | 设置（工具） |

- 详情态用 URL query 保存（`?app=`, `?wt=`, `?project=`, `?id=`），可深链、刷新不丢（对齐现有 `/requests?id=` 与 `?line=` 模式）。
- 离开 `/cleanup*` 路由时：取消活跃扫描/计划执行（提示/自动取消：扫描自动取消；执行中的清理不允许静默取消，弹「清理进行中，是否取消？」）。

## 5. 页面内容层级与关键操作（摘要；完整字段见 `design/ui-specification.md`）

| 页面 | 核心问题（用户进来想干什么） | 主操作 | 次要操作 | 高风险操作 | 关键空/错/权限状态 |
| --- | --- | --- | --- | --- | --- |
| 智能清理（R4 交付；完整原型） | 「能清多少、清什么安全？」 | 开始扫描 / 清理选中项 | 调整范围/保护、重新扫描 | 清空废纸篓（单独确认） | 未扫描、扫描中、无可清理（空）、部分失败、权限受限 |
| 开发清理·项目 | 「哪个项目占最多、哪些能重建？」 | 查看 Rust 产物/清理所选 | 在 Finder 显示、保护项目、切换根目录 | — | 未配置根目录（引导添加）、无项目、权限受限 |
| Rust 产物详情 | 「删哪些？影响多大？现在能删吗？」 | 生成清理计划 | 切换模式、查看保护项 | 完整构建清理 | 正在构建（Blocked）、无 target、自定义目录提示 |
| Worktree | 「哪些能删、删了会丢什么？」 | 仅清理构建产物（R1）；移除 Worktree（保留分支，R2） | 查看位置、仅清理构建产物、重新检查、Finder（无「隔离 ignored 后移除」入口；`.env` 永久保护阻止移除） | 移除明确已集成且完全干净的 Worktree（R2 单独确认）；删除分支不在默认流程（延后评估） | 无 Worktree、目录缺失、未合并/锁定/Detached/疑似已集成/无法确认/构建中/含受保护本地文件阻止 |
| Agent 遗留 | 「Agent 留下了什么？」 | 跳转对应页面 | — | 无（只读） | 无外部 Agent 可观察（未知） |
| 应用 | 「装了什么、卸载会带走什么？」 | 卸载选中项… | 切换残留、搜索、保护 | 深度卸载、卸载系统级组件（跳过） | 空列表、运行中、系统应用、共享容器、权限不足 |
| 应用详情（Inspector） | 「这些关联文件凭什么算它的？」 | 卸载选中项… | 逐项勾选、Finder、保护 | 勾选 D 类数据、move to quarantine | 无关联文件（只显示本体）、名称相似警告 |
| 磁盘分析 | 「空间去哪了？」 | 下钻/跳转清理入口 | 切换列表、扫描此目录 | 无（只读） | 卷不可读、权限受限、子项为空 |
| 大文件/重复文件 | 「这些大文件/副本能删吗？」 | 移入隔离区… | 筛选阈值/保留副本选择 | 隔离副本 | 无结果（提高阈值）、受保护项 |
| 清理历史 | 「上次清了什么、释放多少？」 | 查看详情 | 打开隔离区 | 无 | 空 |
| 隔离区 | 「可恢复什么、占用多少？」 | 恢复 | 清空隔离区 | 彻底删除、清空 | 空、冲突、RecoveryRequired |
| 设置 | 「哪些被保护、权限如何？」 | 添加保护/扫描范围 | 切换自动清除/隐藏文件 | 关闭 | — |

## 6. 交互与导航细节

- **面包屑/返回**：Rust 详情页顶部有 `开发清理 / mux-layer / Rust 构建产物`；Inspector 有关闭按钮；ESC 关闭最上层（Dialog 优先于 Inspector），沿用现有 `useDialogA11y`/`Inspector` 行为。
- **选择态持久**：扫描结果内勾选状态在切 tab 后再回来保留（前端 store/zustand，按 `scanId`）；跨扫描重置。
- **键盘**：Tab 顺序 = 顶部 tab → 内容 → Inspector；列表行可聚焦、`Enter` 打开详情、`Space` 勾选；弹窗默认聚焦取消/关闭按钮、Tab 焦点陷阱、`Esc` 关闭并恢复焦点（R0.1 原型已真实验收）。不能用颜色单独表达风险（Tag 同时带文字）。
- **窗口宽度**：≥1120px Inspector 并排；<1120px 侧栏收窄为 56px，Inspector 浮层覆盖（R0.1 原型 1024×768 等尺寸已真实验收无横向溢出；窄窗口详情抽屉位于导航下方、不遮挡顶栏/导航）。最小窗口 960×600（现有 `tauri.conf.json`）。
- **大数据**：所有列表后端分页（≤200/页）+ 虚拟滚动（超过 200 行时）；行内路径 `ellipsis` + `title` 显示完整；Inspector 展开才拉明细。磁盘分析目录下钻用分页；矩形图仅渲染当前层（≤200 子项，超出合并为「其他」）。
- **空状态**：统一 Blank/Empty 组件 + 一句下一步动作（如开发清理无根目录 → 「添加开发根目录」按钮）。

## 7. 命名（中英文 i18n）

- 中文：清理中心（侧栏名「清理」）；智能清理；概览；开发清理；Rust 构建产物；Git Worktree；Agent 遗留；应用卸载；已卸载残留；磁盘空间；大文件；重复文件；清理历史；隔离区；保护规则。
- 英文：Cleanup Center；Smart Cleanup；Overview；Developer Cleanup；Rust Build Artifacts；Git Worktrees；Agent Leftovers；Application Uninstaller；Leftovers；Disk Usage；Large Files；Duplicate Files；Cleanup History；Quarantine；Protection Rules。
- i18n 键命名空间：`cleanup.*`（新增 `src/lib/i18n/messages/cleanup.ts`，`[zh, en]` 强类型表，沿用现有 `define` 范式）。

## 7. R0.1 导航与原型对齐

- 原型实现位于 `docs/dev/cleanup-center-r0/design/prototype/`（`data.js`/`model.js`/`ui.js`/`views-dev.js`/`views-other.js`/`app.js` + `index.html`/`styles.css` + `fonts/`，离线 `file://` 可开）。
- 原型地址：完整产品 `index.html`；R1 实施 `index.html?mode=r1`（右上「原型预览 · 视图」可切换，非正式产品功能）。
- 4 主页面按 D1 名称：智能清理 / 应用卸载 / 开发清理 / 磁盘分析；工具入口 历史 / 隔离区 / 设置；R1 仅显示 开发清理 / 磁盘占用 / 历史 / 设置。
- 实机截图与验收见 `docs/dev/cleanup-center-r0-1/evidence/screenshots/` 与 `validation/`。