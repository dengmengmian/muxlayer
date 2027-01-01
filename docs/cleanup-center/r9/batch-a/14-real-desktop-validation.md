# 14 真实 Desktop 验收状态

**结论：NOT_EXECUTED（未启动真实 Tauri Desktop 进行 D01–D30 交互验收与截图）。**
本会话完成了编译/类型/自动化与 Tauri 共享层集成验证，但不能替代真实 Desktop 验收，门禁 A36/A37 标 NOT_EXECUTED。

## 已完成的替代验证

| 验证 | 结果 | 证据 |
|---|---|---|
| 前端 TypeScript | PASS | `./node_modules/.bin/tsc --noEmit` 无错误 |
| 前端清理相关单测 | PASS | `vitest run src/lib/bindings.test.ts src/store src/pages/cleanup src/types/cleanup.test.ts` → 9 files / 59 tests；新增 `src/store/cleanupScan.test.ts` 3 tests PASS（单次 unified 请求、失败/取消） |
| Tauri 绑定生成 | PASS | `cargo test --lib specta_export_tests::full_export_covers_all_domains` 重新生成 `src/lib/bindings.ts` |
| Tauri 编译 | PASS | `cargo check`（debug）通过 |
| Tauri 共享层索引/事件集成 | PASS | `cleanup_r9_unified_test`：索引同步/分页/重启恢复/reset、真实 FSEvents → 增量刷新 2 tests PASS |
| 真实 Desktop D01–D30 | NOT_EXECUTED | 未构建/启动桌面 GUI 包，未做 960×600/1280×800/1440×900、浅/深色、中英文交互与截图 |

## 未完成项（阻塞 A36/A37）

- 未实际运行 Tauri Desktop 验证“点击开始扫描 → 数秒内首批结果 → 切换页面复用 → 文件变化自动刷新 → 重启快速恢复”。
- `cleanupScan.ts` 已替换为单次 `cleanup_unified_scan_start`，但模块视图（disk/large/dupes/dev/smart）仍由后端依次触发既有任务后由前端 `refreshModuleViews` 读取；Dashboard 首页/索引恢复 UI 尚未接入 `cleanup_index_summary`。
- `CleanupIndexUpdated` 事件后端已发出，前端 CleanupLayout 尚未订阅刷新 UI。
- 旧 `FullScanPhase` 文案仍沿用 disk/large/dupes/dev/smart（index 阶段映射到 disk）。
