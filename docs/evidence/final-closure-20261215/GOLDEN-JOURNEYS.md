# R5 · 可重复黄金链路（G01–G15）与证据

环境：macOS arm64（Darwin 27.2.0），候选 Release CLI `src-tauri/target/aarch64-apple-darwin/release/agentgate-serve`（2.0.13，源提交 `9d2c5b1` 的二进制构建；真实客户端 Codex CLI 0.162.1 / Claude Code 2.1.339，真实 DeepSeek `deepseek-flash`）。所有真实链路使用隔离临时 `HOME` / `MUXLAYER_DB_PATH`，测试前清除代理环境变量并显式 `NO_PROXY=127.0.0.1,localhost`。脚本不回显、不落盘 API key、请求体或响应全文。

重复执行：

```bash
MUXLAYER_REAL_DEEPSEEK_KEY=... python3 scripts/golden_journeys.py \
  --bin src-tauri/target/aarch64-apple-darwin/release/agentgate-serve \
  --out docs/evidence/final-closure-20261215/golden-journeys.json
node scripts/capture_ui_states.mjs
```

## 状态总表

| Journey | 结果 | 证据/说明 |
| --- | --- | --- |
| G01 QuickSetup | PARTIAL | Vitest `QuickSetup` / `providerAutoSetup` 15 项通过（部分成功判定、能力探测失败、重试再激活、不覆盖手选模型）；真实 GUI 点击设置未自动化，标记 PARTIAL。UI 夹具截图 `screenshots/ui-normal.png` |
| G02 真实 Codex + DeepSeek | PASS | 真实 `codex exec`（0.162.1）经候选网关 `/v1/responses` 返回 `OK`，耗时 1002ms；本条真实运行暴露并修复了 `deepseek_web_search` 与其它工具冲突（提交 `d216988`），请求日志 trace 含 `deepseek_web_search_requires_exclusive_tools` 诊断 |
| G03 真实 Claude Code + DeepSeek / MiMo | PARTIAL | DeepSeek PASS：真实 `claude -p`（2.1.339）经 `/v1/messages` 返回 `OK`，耗时 902ms（客户端有 `unrecognized_model` 提示但退出码 0）；MiMo BLOCKED：隔离环境无 MiMo 凭证（未设置 `MUXLAYER_REAL_MIMO_KEY`） |
| G04 CodeLeveler 真实 attach / 执行 / 日志 | NOT_TESTED | 63 项会话宿主单测通过；本轮未在 2.0.13 候选上重跑真实 CodeLeveler 运行时交互。旧版 2.0.12 Phase 2 证据见 `docs/evidence/muxlayer-remote-phase2/`，不可替代 2.0.13 证据 |
| G05 路由/供应商切换 | PASS | 真实网关：manual 路由先走 DeepSeek A，切到 DeepSeek B 后日志 provider=B；再改全局 active 为 A，协议路由仍保持 B，全局与协议路由互不覆盖（`golden-journeys.json`） |
| G06 真实故障转移 / 恢复 / 配置还原 | PARTIAL | 真实 failover PASS：主供应商本地 stub 返回 503（收到 1 次请求），网关自动切真实 DeepSeek B 返回 200（197ms）；网关重启后同 DB 供应商与请求成功（G14 同场景）；配置导出/导入/回滚仅由存储层单测覆盖，未走真实 UI |
| G07 MCP 创建 / 重命名 / 冲突 / 删除 / 回滚 | PASS（自动） | 真实临时 HOME 文件系统测试：`upsert_and_delete_*`、`rename_codex_mcp_server_is_atomic_and_preserves_env_and_siblings`、`rename_conflict_rejects_without_touching_config`；页面 Vitest 覆盖失败保留旧服务、冲突不发后端、原子重命名不删再建（7 项）；未在真实安装桌面逐点击复验 |
| G08 Instructions 跨 scope | PARTIAL | `Instructions.test.tsx` 覆盖范围切换与未保存拦截；跨 scope 读写真实文件未在本轮单独自动化 |
| G09 Agent Gateway 启动/停止/重启 | PARTIAL | Rust 进程 owner 生命周期回归（63 项会话宿主 + process owner 5 项）通过；安装了候选桌面 App 的启停/重启交互未完整自动化 |
| G10 多会话切换 | PARTIAL | Sessions Vitest：`clears the draft and previous live view when switching sessions`；真实 CodeLeveler 多会话未在 2.0.13 重跑 |
| G11 Submit / Steer / Cancel / Approval / Clarification | PARTIAL | `session_host` 协议与状态机测试（模拟真实 wire 帧）覆盖；真实 CodeLeveler 运行时交互未重跑（G04 同因） |
| G12 outcome unknown / reconnect / runtime restart / duplicate op | PASS（自动） | `outcome_unknown_is_not_sent_again`、`outcome_unknown_reconciles_from_snapshot_without_resent_send`、`outcome_unknown_without_snapshot_evidence_stays_unknown`、`reused_message_id_with_different_content_is_rejected`、`stale_snapshot_response_cannot_overwrite_new_generation`、approval unknown 对账等通过 |
| G13 真实用量/成本/缓存/预算 | PASS | 9 次真实请求：input=20520、output=179、cost=$0.010618、cache_read=3584、cache_write=0；客户端识别 Claude Code / codex_exec/0.162.1 / golden-journey；预算阈值触发后请求被拦截（HTTP 500，响应体含 budget 说明，成功日志数保持 3 不变） |
| G14 已安装 App 重启恢复 | PARTIAL | 隔离 HOME 的候选 CLI 重启后同 DB 请求成功、供应商持久化；候选 `.app` 隔离启动/重启证据见 `INSTALLED-APP-EVIDENCE.md` |
| G15 长上下文 / 自动压缩 | PARTIAL | `auto_compact` 17 项通过：新配置默认关闭、带 `[1m]` 窗口解析、failover 摘要去重且只调用一次、摘要 3000/1000 token 计入 `/internal/compact` 与 cost>0、tool_call/tool 配对不拆；真实开启自动压缩的长上下文触发未在本次运行（默认关闭，避免未经授权语义压缩与额外费用） |

## 时序指标（真实 DeepSeek 小请求，3 次中位数）

| 指标 | 定义 | 数值 |
| --- | --- | --- |
| BCT | 基线客户端时间：直连 DeepSeek Chat Completions（不经 MuxLayer） | 405.4 ms |
| SCT | 会话客户端时间：同请求经候选网关（客户端墙钟） | 444.1 ms |
| Gateway-added latency | SCT − BCT | 38.7 ms |
| Closeout Overhead | SCT − 网关日志 latency_ms 中位数（443ms） | 1.1 ms |

说明：以上为真实网络单次小请求样本，受上游波动影响，仅作候选观测记录；不是严格压测 SLA。

## 截图证据（UI 夹具，非真实操作）

`scripts/capture_ui_states.mjs` 使用生产前端构建产物 + 隔离 Tauri IPC mock 截图，脚本退出 0、无 pageErrors：

| 状态 | 文件 |
| --- | --- |
| normal | `screenshots/ui-normal.png`（Providers 列表，真实 DeepSeek 配置形态夹具） |
| loading | `screenshots/ui-loading.png`（Providers 加载中） |
| error | `screenshots/ui-error.png`（Provider database unavailable + 重试） |
| empty | `screenshots/ui-empty.png`（无供应商空状态） |
| executing | `screenshots/ui-executing.png`（Sessions，CodeLeveler 运行中 live 视图） |

这些截图只证明前端状态渲染；真实操作通过来自上述真实客户端/网关 / 文件系统测试与安装 App 证据，不把 Playwright 渲染通过等同于真实操作通过。

## 平台与未覆盖项（诚实状态）

| 项 | 状态 | 原因 |
| --- | --- | --- |
| macOS arm64 候选构建与真实 DeepSeek/Codex/Claude | 已执行 | 本机环境 |
| macOS x86_64 / universal | NOT_TESTED | 未交叉构建/实机运行 |
| Windows 11 | BLOCKED | 当前环境为 macOS；Windows 专用进程 owner/zip 路径未实测 |
| Linux | NOT_TESTED | 未在 Linux 容器/主机实跑 |
| MiMo 真实供应商 | BLOCKED | 无可用 MiMo 凭证 |
| 真实 CodeLeveler 2.0.13 运行时 attach/steer/approval/clarification | NOT_TESTED | 未在本轮重跑交互 dogfood |
| 真实 GUI QuickSetup / 配置回滚点击链路 | NOT_TESTED | 仅单测与夹具截图 |
| 自动压缩真实长上下文触发 | NOT_TESTED | 默认关闭；仅单测+wiremock 验证计费/去重 |
