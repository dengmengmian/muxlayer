# 正式界面视觉审查

已实际查看 70 张真实 Tauri 窗口截图（全部在 `evidence/screenshots/`），对照 R0.1 原型与现有 MuxLayer 设计语言评审并迭代。

## 覆盖截图（节选）

- 首次进入/开发根：`01-first-entry.png`、`reload-03.png`、`16-cleanup-settings.png`、`reload-10.png`、`reload-13.png`
- 扫描：`02-scanning.png`、`13-scanning.png`、`34-scan-cancelled.png`、`33-permission-incomplete.png`
- 结果/多选/隐藏选择/详情：`03-multi-project-results.png`、`04-multi-select.png`、`05-hidden-selection.png`、`06-project-detail.png`、`07-sorted-by-cleanable.png`、`15-sorted-build.png`、`en-project-detail-latest.png`
- Rust 页/计划/执行/结果/跳过：`08-rust-page.png`、`09-rust-selected.png`、`en-rust-latest.png`、`10-plan-dialog.png`、`11-executing.png`、`12-result.png`、`18-plan-protection-skip.png`、`22b-build-in-progress-plan.png`、`23-build-conflict-result.png`
- 批量/Worktree：`20-batch-selected.png`、`21-batch-plan.png`、`22-batch-result.png`、`24-worktrees-grouped.png`、`25-worktree-detail.png`、`26-worktree-plan.png`、`27-worktree-result.png`
- 历史/重启/设置：`28-restart-cleanup.png`、`29-restart-settings.png`、`30-history.png`、`31-history-detail.png`、`reload-06.png`、`reload-07.png`、`cancel-result.png`、`cancel-history-detail.png`、`reload-13.png`
- 磁盘占用页：`36-disk-page.png`
- 主题/响应式/中文：`37-dark-dev.png`、`38-dark-worktrees.png`、`39-narrow-dev.png`、`40-narrow-detail.png`、`41-narrow-worktree.png`、`42-min-dev.png`、`43-large-dev.png`、`zh-dev-01.png`、`zh-dev-02.png`

## 窗口尺寸

- 默认/常用：1280×800（逻辑，Retina 2560×1600）。
- 其他验证：1440×900（大窗口截图 `43-large-dev` 等）、窄窗口约 1024×768 及当前最小支持宽度（`39-41`、`42-min-dev`）；设置页临时放大到 1280×1257（受屏幕高度限制）查看内置保护列表（`reload-13.png`）。
- 本轮 Tauri 窗口最小尺寸由既有配置决定；未修改窗口全局行为。

## 评审发现与已修问题

| 发现 | 修复 | 证据 |
|---|---|---|
| 英文界面出现后端中文原因（Worktree Notes、Rust row reasons、计划/历史 outcome） | `localizeBackendText` 扩展精确映射+可嵌入 token+前缀规则；PlanDialog/HistoryPage/WorktreesPanel/Rust 页面统一使用；单复数修复 | `reload-05.png`、`reload-07.png`、`cancel-history-detail.png`、`PlanDialog.test.tsx` |
| History skipped-only 显示 Partially completed 误导 | `historyDisplayStatus` 在 0 完成/0 失败且仅跳过时显示 “Skipped — nothing deleted”，有失败时不弱化 | `reload-06.png`、`cleanupFormat.test.ts` |
| 取消结果卡片 “Completed items” 把 partial 计为完成 | 卡片显示纯完成数 + partial/cancelled 副说明；历史详情按 items 拆分 Completed / Partially completed / Cancelled，Skipped 扣除 cancelled | `cancel-result.png`（修复前）、`cancel-history-detail.png`（修复后部分）、测试 |
| 窄主区路径逐字换行 | 列表/Worktree 路径 truncate + `title` 完整路径；详情抽屉可换行 | `03`、`24`、`en-project-detail-latest.png` |
| Rust 页 Clear selection 只清当前项目造成困惑 | 改为全局清空；选中其他项目时显示 “{n} selected items belong to other projects” | `en-rust-latest.png`、i18n |
| Worktree 无选择时底栏重复出现提示 | 仅在有选择或错误时显示底栏 | `reload-05.png` |
| History 行时间无详情入口/键盘可访问 | 时间 cell 改为 `button aria-label="View details"` | `reload-06.png` |
| 设置页内置保护为中文 | 新增中英文键与值/说明本地化 | `reload-13.png` |
| 路径过长/固定底栏 | 主区可滚动；底栏固定且页面预留内容空间，截图中最后一行不被遮挡 | `reload-04.png`、`zh-dev-02.png` |

## 结论

布局/交互与 R0.1 原型方向一致（顶部页签 + 表格/详情抽屉 + 固定操作栏 + 对话框），未发现导航重复、内容遮挡、横向溢出、浅/深色对比度不足或未实现入口。英文/中文、浅色/深色、窄/大窗口均通过视觉审查。原生系统组件（NSOpenPanel）在真实 macOS 会话中可打开。
