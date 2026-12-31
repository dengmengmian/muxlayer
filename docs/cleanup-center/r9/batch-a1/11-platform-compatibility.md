# 11 平台兼容矩阵（Batch A.1）

| 能力 | macOS | Windows |
|---|---|---|
| 原生枚举（bulk/dir info） | 实现 + 真实只读扫描 + 测试 | 源码已有；`muxlayer-cleanup` 交叉 check PASS；真机 BLOCKED |
| 文件身份 / 分配大小 / 时间 / 稀疏 / 云占位 | 实现 + 实测 | 源码实现（FileIdExtd/Both、AllocationSize、ChangeTime、Sparse、Reparse/Recall）；真机未验 |
| nlink 未知语义 | 原生提供 | 保守 `nlink_known=false`；批量原生获取未实现/未验 |
| 事件源 | FSEvents（真实事件测试通过） | `WindowsChangeWatcher`（ReadDirectoryChangesW + USN 连续性）源码接线；未编译/未运行 |
| 索引 crate 编译 | PASS | **BLOCKED**：bundled SQLite cc-rs 交叉编译缺 MSVC `stdlib.h` |
| Tauri 桌面编译 | lib `cargo check` PASS；未构建 GUI 会话 | NOT_EXECUTED |
| 真机运行验收 | 自动化/只读实测；真实 Desktop NOT_EXECUTED | BLOCKED；验收脚本已提供 |

详见 `evidence/platform-matrix.json` 与 `scripts/cleanup-engine-audit/windows/README.md`。
