# MuxLayer 2.0.13 · 最终收尾与 Orca 对标证据

2026-12-15。只保留可复核的计数、状态、耗时、哈希与截图；不包含 API key、用户历史、真实配置或凭据截图。

| 文件 | 内容 |
| --- | --- |
| `CLOSURE-LEDGER.md` | R0 提交/工作区审计与 R1 缺陷逐项闭环 |
| `ORCA-CONTRACT-AUDIT.md` | R2 Orca 合约对照（身份/generation/幂等/游标/outcome unknown/协议版本） |
| `AUTO-COMPACT-AUDIT.md` | R3 自动压缩/用量独立审计（默认关闭、窗口、工具配对、摘要计费/预算、旧库歧义） |
| `ORCA-BENCHMARK.md` | R4 Orca 产品/交互对标与下一阶段建议 |
| `GOLDEN-JOURNEYS.md` | R5 G01–G15 状态表、指标定义与未覆盖项 |
| `golden-journeys.json` | 候选 Release CLI 真实验收原始结果（无密钥/正文） |
| `INSTALLED-APP-EVIDENCE.md` / `installed-app.json` | 候选 DMG 隔离安装、重启恢复与真实窗口截图 |
| `screenshots/` | UI 五态夹具截图（normal/loading/error/empty/executing）+ 候选 App 窗口截图 |
| `INDEPENDENT-VALIDATION.md` | R6 独立复验记录（命令、计数、发现） |
| `FINAL-REPORT.md` | R6 最终报告：实现/验证/阻碍/哈希/GO 判定 |

复现脚本：`scripts/golden_journeys.py`、`scripts/capture_ui_states.mjs`、`scripts/verify_installed_candidate.py`。真实供应商凭证只能通过环境变量注入，不写入仓库。
