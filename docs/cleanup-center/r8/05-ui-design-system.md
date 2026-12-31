# R8 统一 UI 规范（实现对照）

- 基础 Token：`src/index.css` 末尾新增 `--cleanup-*-bg/fg`（蓝/紫/橙/绿/红/中性）并定义 `[data-theme="dark"]` 版本；其余全部使用既有 MuxLayer 语义类。
- 布局：`CleanupPageShell` 统一 `max-w-[1260px]` `px-6 pt-6`；固定底部栏 `SelectionBar`（高 12px 上下内边距、主按钮右侧、清除按钮次级）。
- 标题：19px/600；区块标题 15px/600；正文 13px；辅助 11–12px；数字使用 `cleanup-num`（tabular-nums + 右对齐）。
- 列表：`cleanup-panel`（1px 边框、11px 圆角）；`cleanup-row`（64px 最小高、14px 间距）；`cleanup-line-row`（表格行 13px/17px）；勾选框点击不触发行点击（`Checkbox` stopPropagation）。
- 扫描状态：`ScanningView`（不确定进度条 + 阶段文案 + 停止按钮 + 可切页提示）；有旧结果时使用 `ScanStrip` 保持数据可见。
- 状态语义：`Tag` 使用 `neutral/warn/live` 等既有 tone；图标底色采用低饱和 tint；危险操作使用 `danger` 按钮与红色确认。
- 可访问性：列表行 `role=button` + Enter/Space；勾选框带名称；弹窗沿用 `Dialog` 焦点陷阱/Esc；图标 `aria-hidden`。
