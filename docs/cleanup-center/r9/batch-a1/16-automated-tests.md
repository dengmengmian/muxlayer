# 16 自动化测试（Batch A.1 实测）

## 统计口径

- `TEST_DISCOVERED` = 各测试二进制/文件列出的用例数；`TEST_EXECUTED` = 实际运行（含内部 skip-note 的显式跳过仍计入执行但标注）；`PASSED/FAILED/SKIPPED/BLOCKED` 分列。

| 套件 | 命令 | 结果 | 说明 |
|---|---|---|---|
| muxlayer-cleanup | `RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-cleanup --offline --no-fail-fast` | **228 passed / 0 failed**（31 个测试二进制） | 本批次未改动 cleanup crate；回归确认既有安全/计量/扫描测试 |
| muxlayer-index | `RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-index --offline --no-fail-fast` | **46 passed / 0 failed**（lib 4 + incremental 24 + index 18） | 新增：coverage/错误记录、延迟索引回滚恢复、canonical scopes、staging 发布与回收 |
| Tauri cleanup unified | `cd src-tauri && cargo test --test cleanup_r9_unified_test --offline` | **5 passed / 0 failed** | 新增：排除规则全量/增量、watcher 不可用强制全量、多 scope 不重复汇总、coverage 字段 |
| Frontend typecheck | `./node_modules/.bin/tsc --noEmit` | PASS（0 error） | 含新增类型 |
| Frontend cleanup tests | `vitest run`（11 文件：store/cleanup 相关、components/cleanup、pages/cleanup） | **66 passed / 0 failed** | 新增 partial 状态保留、模块完成流式刷新用例 |
| Frontend 全量测试 | `./node_modules/.bin/vitest run` | **82 files / 1143 passed / 0 failed** | 22.27s；包含 cleanup 相关 66 项 |
| Windows cleanup compile | `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` | PASS（0 error，3 既有 warning） | 交叉编译 |
| Windows index compile | `cargo check -p muxlayer-index --target x86_64-pc-windows-msvc --offline` | **BLOCKED** | bundled SQLite 的 cc-rs 交叉编译缺少 MSVC `stdlib.h`；未删除真实 SQLite、未以空实现替代 |
| 格式检查 | `cargo fmt --all -- --check` | **FAIL（历史遗留）** | 仓库多个既有文件（cleanup crate 等）未格式化；本批次未做全仓格式化 |
| Clippy | 见最终门禁 | 待记录 | — |

## 未执行

- 真实 Desktop 交互验收与截图。
- Windows 真机测试（所有 Windows 脚本未运行）。
- 真实性能基准的 Desktop 端到端测量。
