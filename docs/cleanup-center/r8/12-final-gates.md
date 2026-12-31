# R8 最终门禁

状态取值：PASS / FAIL / PARTIAL / BLOCKED / NOT_EXECUTED / NOT_APPLICABLE。所有结论均来自本地实际执行证据；未执行项不标 PASS。

| 门禁 | 状态 | 证据 |
|---|---|---|
| TypeScript 类型检查 | PASS | `pnpm exec tsc --noEmit` 0 error |
| ESLint | PASS | `pnpm exec eslint src --max-warnings=0` |
| Prettier | PASS | `prettier --check "src/**/*.{ts,tsx,css}"` |
| UI CSS/对比度/字号约束 | PASS | `pnpm test:ui-css`（62 组对比度，字号≥12px，焦点/动效） |
| 前端全量单元测试 | PASS | `pnpm exec vitest run`：81 文件 / 1138 用例 |
| Rust 格式 | PASS | `cargo fmt --check` |
| R8 全盘发现核心测试 | PASS | `r8_full_disk_dev_test` 5/5 |
| Cargo 锁测试 | PASS | `cargo_lock_test` 3/3（按 Cargo 1.98 实际行为更新） |
| Tauri 清理集成 | PASS | `cleanup_r7_test` 10/10、`cleanup_fault_injection_test` 8/8 |
| 全量 core cargo 测试 | PARTIAL | 当前机器基线环境限制：缺少 1.94.0/1.95.0 pinned 工具链、sccache 与 incremental 冲突、隔离 HOME pnpm 需缓存包装；详见 `07-test-results.md`，未把环境失败伪报为通过 |
| 隔离 Lab 真实 Desktop | PASS | `s_r8_desktop.py --mode lab` 62/62，198.1s，38 张截图，见 `08-desktop-acceptance.md` |
| 真实 HOME 只读验收 | PASS | `--mode home` 9/9，390.4s；扫描 365.8s；history=0、quarantine=0、sentinel 0；见 `09-real-home-readonly.md` |
| 独立代码评审 | PASS | 8+1 项问题已修复，见 `11-independent-review.md` |
| BUG-01..10 修复 | PASS | 见 `13-known-defects-and-fixes.md`（其中需真实环境的项目已由上述 Desktop 验收覆盖） |
| 本地 main 合入 | PASS | 本地 `main` = `0cf9e038`（merge `dbc1de9`），未 push/未 tag |
| 临时资源清理 | PASS | 见 `14-integration-and-cleanup.md`；证据目录保留在项目外 |
| 正式文档脱敏 | PASS | 仓库文档不含真实 HOME 文件名/密钥/扫描原始数据；截图证据在 `/private/tmp/muxlayer-cleanup-r8-evidence/` 不提交 |
| Windows / 其他平台真机 | NOT_EXECUTED | 本项目仅 macOS 真机验收；未宣称 Windows 通过 |
| 远程 push / tag / release | NOT_APPLICABLE | 按任务要求禁止，未执行 |

## 证据路径

- 仓库：`docs/cleanup-center/r8/`
- 项目外临时证据（保留）：`/private/tmp/muxlayer-cleanup-r8-evidence/`（`result-lab.json`、`result-home.json`、`home-summary.json`、`screenshots/`）
- 主分支 HEAD：`0cf9e0381d7131c70a62fa299f89aedef4c3f769`
