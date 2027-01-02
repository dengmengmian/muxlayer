# F5 Desktop 真实验收

## 状态：BLOCKED / NOT_EXECUTED
- 预检：`ioreg` 显示 `CGSSessionScreenIsLocked = Yes`；`pmset` 显示 `UserIsActive 0`。按约束不绕过锁屏、不改 TCC/AX 权限、不替换已安装应用。
- 未构建/启动本轮隔离验收 Tauri 应用，未验证真实 WebView/React 渲染/IPC/文件操作。
- D01–D40、D41–D55 全部未执行（0/40、0/55）。
- 前端层面仅完成：`tsc --noEmit` PASS；cleanup 相关 vitest 子集通过（45 tests）；AppsPage 可见行富化逻辑实现但无组件测试；未验证真实 Tauri IPC 与桌面交互。
- 需在解锁交互会话中补做；不得以 store 单测或构建成功替代真实 Desktop 验收。
