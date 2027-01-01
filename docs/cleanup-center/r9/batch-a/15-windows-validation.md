# 15 Windows 验证状态

- 已实现（代码存在，编译检查通过）：
  - `inventory/windows.rs`：`FileIdExtdDirectoryInfo`/`FileIdBothDirectoryInfo` 枚举、128-bit FileId、Volume serial、AllocationSize、Change/WriteTime、reparse/cloud/sparse 标记、长路径、`FileStandardInfo` nlink 按需查询、`FileIdInfo` 身份。
  - USN Journal：`query_journal` / `read_changes`（journal id / lowest valid usn / wrap 错误） / `enumerate_mft`（可选增强，非基础依赖）。
  - 标准权限降级：`notify::wait_for_changes`（ReadDirectoryChangesW，overlapped、超时、缓冲区溢出标记）。
  - 跨平台 USN 游标连续性状态机（`muxlayer-index::watcher::UsnCursorState`）有单元测试。
- 已编译验证：`cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` → 0 error。
- 未完成/未验证：
  - 无 Windows 真机/VM/CI；`WINDOWS_NATIVE_RUNTIME = BLOCKED`，`WINDOWS_REAL_BENCHMARK = NOT_EXECUTED`。
  - `muxlayer-index`（bundled SQLite）无法在 macOS 交叉编译到 Windows，Windows 索引构建需要在 Windows CI 编译验证。
  - Tauri `unified.rs` 的 Windows 事件监控目前只提供 FSEvents 分支；Windows USN/ReadDirectoryChangesW 接线到 coordinator 尚未完成（需要在 Windows 环境接入 USN 轮询 + dirty 目录映射并运行验收）。
  - 不声称 Windows 清理/隔离/恢复/应用卸载（Batch B/D）。
