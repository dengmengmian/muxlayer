# Windows 平台验收

| 项目 | 结果 | 依据 |
|---|---|---|
| cleanup MSVC 交叉检查 | PASS | `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` exit 0 |
| index MSVC 交叉检查 | BLOCKED/FAIL | `libsqlite3-sys v0.40.0` bundled C 编译 clang 报 `stdlib.h` not found（无 MSVC SDK） |
| Tauri Windows 检查 | BLOCKED | `--offline` 缺 `vswhom v0.1.0` crate，且缺 MSVC SDK |
| Windows 原生运行 | BLOCKED | 当前环境无 Windows VM/MSVC/原生系统；未执行 Windows 原生测试矩阵 |
| Windows 验收包 | PARTIAL | 仓库存在 `scripts/cleanup-engine-audit/windows` 诊断脚本，但未在本轮 Windows 原生环境验证 |

未宣称双平台全部通过；`WINDOWS_CLEANUP_COMPILE=PASS`、`WINDOWS_INDEX_COMPILE/WINDOWS_TAURI_COMPILE/WINDOWS_NATIVE_RUNTIME=BLOCKED`。
