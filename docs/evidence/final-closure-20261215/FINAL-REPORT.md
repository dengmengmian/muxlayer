# MuxLayer · Final Closure & Orca Benchmark · FINAL REPORT

日期：2026-12-15（本机 macOS arm64）。

## 结论

- **IMPLEMENTATION STATUS**：**COMPLETE（本轮范围）**。R0 审计/本地检查点、R1 缺陷收尾、R2 合约修复、R3 自动压缩策略、R4 Orca 对标、R5 可重复真实验收脚本与证据、R6 报告均已完成。真实 Codex 0.162.1 + DeepSeek 验收中发现并修复了 `deepseek_web_search` 与其他工具冲突（提交 `d216988`）。
- **VALIDATION STATUS**：**PARTIAL（不可声明 FINAL PASS）**。真实 DeepSeek/Codex/Claude、路由切换、真实 failover、用量/成本/预算、隔离 DMG 安装与重启恢复、全套 Rust/前端自动测试已通过；但真实 CodeLeveler 2.0.13 交互、MiMo、真实 GUI 全链路、Windows/Linux/x86_64、fresh RustSec DB、正式签名/公证均未满足。
- **正式发版判定：NO-GO**（阻塞项见下）。候选包可用于内部隔离验收；不得作为正式 Release 发布，不 push、不打 tag、不创建 Release。
- 等待下一阶段授权。

## 候选身份与产物哈希

| 项 | 值 |
| --- | --- |
| 版本 | 2.0.13 |
| 候选产品源 Git SHA | `9d2c5b107b1f2510cae63055183c975a8b7d978b`（包含 `eaf8f5c`、`d216988`；证据脚本/报告为后续本地提交） |
| 基线检查点 | `298472a56ce45dbdf2ed194275cee16ea5e08688` |
| DMG | `src-tauri/target/release/bundle/dmg/MuxLayer_2.0.13_aarch64.dmg` · SHA256 `f1fb60cf82f0f72d43d70fd7a6c6b853c9d354eba448d63ece15d7b92bd3190d` |
| 候选 Release CLI / App sidecar | `agentgate-serve` · SHA256 `9a4ee2e6ff32428d12a2ea3989e0fb2b69fcdfd6f9265955f8e2bd9b08e5ed08` |
| App 主程序 | `MuxLayer.app/Contents/MacOS/agentgate` · SHA256 `bad7d3b1e8fce98b4b2bdd9987984eef1582d215ddc9d97ebf311c8c69435205` |
| 构建说明 | 本地无 updater 私钥，使用 `createUpdaterArtifacts=false` 覆盖构建 `.app`/`.dmg`；ad-hoc 签名，未 notarize。未写 `/Applications`，未覆盖用户已安装 App |

## 已解决

- R1 全项：连接测试 400/404 判失败并按真实协议/路由模型探测；QuickSetup 完整判定与重试；MCP 原子重命名/冲突/失败保留旧服务；后台模型探测不覆盖手选模型；Agent Gateway 状态一致；流式取消(499)/错误(502) 终态；DeepSeek `web_search` 显式降级诊断（含真实 Codex 混合工具 400 修复）；进程 owner 并行 `setpgid` 竞态根因修复；L2 权限测试隔离；依赖漏洞升级与审计豁免记录；路由与全局 Active Provider 解耦。
- R2：stale snapshot generation/socket fence、跨 namespace 精确会话匹配、同 id 不同载荷冲突、outcome unknown 快照对账且不重发、approval/clarify 未知对账、不兼容协议 major 明确报错、订阅先于 resync。
- R3：新配置自动压缩默认关闭（policy/DB/UI）；旧库显式值保留并披露歧义；`[1m]` 限定符模型窗口解析；工具调用/结果配对不拆；failover 单请求摘要去重；摘要 token/cost 计入 `/internal/compact`、全局统计与预算缓存失效；并发上限 2。
- R5 真实证据：真实 Codex CLI `codex exec`（0.162.1）+ DeepSeek 返回 OK（1002ms）；真实 Claude Code 2.1.339 + DeepSeek 返回 OK（902ms）；三协议非流/流式探针 200；G05 路由/供应商切换保持互不覆盖；G06 503 主供应商→真实 DeepSeek B 200（197ms）；G13 9 次请求 input=20520/output=179/cost=$0.010618/cache_read=3584，预算拦截不落上游；候选 DMG 隔离安装/重启/数据持久化 PASS，真实用户 DB mtime/size 前后不变；5 个 UI 状态截图 + 真实候选 App 窗口截图。

## 未解决 / 未验证 / 受阻

| 类别 | 项 | 状态 | 影响 |
| --- | --- | --- | --- |
| 未解决 | 日预算拦截 HTTP 状态为 500（响应体含 budget 说明） | 已知低风险 | 客户端可能按 5xx 重试/告警；建议后续映射 4xx |
| 未解决 | MuxLayer 操作账本/generation 仅内存 | 残余契约缺口 | 桌面重启后无法延续 MuxLayer 账本；依赖 CodeLeveler durable receipt/快照 |
| 未解决 | 旧库自动压缩历史默认值歧义 | 已披露 | 旧库需用户确认设置 |
| 未验证 | 真实 CodeLeveler 2.0.13 attach/execute/log、steer/approval/clarification/multi-session（G04/G10/G11） | NOT_TESTED | 仅 63 项 session_host 单测与旧版 2.0.12 Phase2 证据 |
| 未验证 | 真实 GUI QuickSetup / Instructions 跨 scope / 配置回滚（G01/G06 部分/G08/G09） | PARTIAL | 仅单测/夹具；候选 App 仅验证启动/重启 |
| 未验证 | 自动压缩真实长上下文开启触发（G15） | PARTIAL | 默认关闭；仅单测/wiremock 验证 |
| 受阻 | MiMo 真实凭证（G03 MiMo） | BLOCKED | 隔离环境无 `MUXLAYER_REAL_MIMO_KEY` |
| 受阻 | Windows 11 / Linux / macOS x86_64 | BLOCKED / NOT_TESTED | 当前仅 macOS arm64 实机 |
| 受阻 | RustSec 最新 advisory DB | BLOCKED | 在线 fetch 90s 超时；本地 DB 快照 2026-11-09；本轮 `cargo audit --no-fetch --stale` 0 漏洞/15 warnings |
| 受阻 | 正式 Developer ID 签名、notarization、updater 产物签名 | BLOCKED | 本地无签名/更新器私钥；候选仅 ad-hoc |
| 工具链 | Playwright 冒烟脚本本地 Chrome 关闭滞留；CLI bin 3 条既有 clippy 警告 | 记录 | 未阻断仓库 CI 命令；新 `capture_ui_states.mjs` 已无滞留 |

## 工程门禁摘要

| 门禁 | 结果 |
| --- | --- |
| 前端 format/lint/build/brand/docs/version | PASS |
| 前端 Vitest | 63 文件 / 522 测试 PASS + UI CSS PASS |
| Rust fmt / clippy CLI lib / clippy desktop all-targets | PASS |
| Rust CLI lib 测试 | 1553 passed / 0 failed / 3 ignored |
| Rust desktop lib 测试 | 1930 passed / 0 failed / 3 ignored |
| quickstart smoke | PASS |
| pnpm audit（prod，官方 registry） | PASS：0 vulnerabilities |
| cargo audit（本地 stale DB） | PASS：0 vulnerabilities / 15 warnings + 6 条有理由 ignore；在线刷新受阻（90s 超时） |
| bindings 漂移 | PASS（无 diff） |

详细记录：`INDEPENDENT-VALIDATION.md`、`CLOSURE-LEDGER.md`、`GOLDEN-JOURNEYS.md`、`installed-app.json`、`golden-journeys.json`。

## 安全与数据正确性

- 无真实 API key/token/用户数据写入仓库；`scripts/golden_journeys.py` 仅从环境变量接收真实 key，证据仅记录状态/计数/耗时；真实密钥未出现在 argv/日志/报告中。
- 所有真实验收运行在临时 HOME/DB，脚本验证真实用户 `~/Library/Application Support/com.mengmian.agentgate/agentgate.db` mtime/size 前后一致。
- 用量/成本/缓存真实记账正确（9 请求、input/output/cache/cost 与真实响应一致）；预算拦截不调用上游且不新增成功日志；重启后供应商与设置持久化；自动压缩新库默认关闭。
- 残余安全注意：RustSec 最新库未刷新；Tauri updater Windows-only zip 豁免；候选包本地 ad-hoc 签名不可分发。

## 下一阶段建议

1. 在 CI（有网 + 正式签名密钥）重跑最新 RustSec `cargo audit`、Developer ID 签名/公证与 updater 产物验证。
2. 补真实 CodeLeveler 2.0.13 交互 dogfood（attach/execute/steer/approval/clarification/multi-session）与真实 GUI QuickSetup/配置回滚/Instructions 跨 scope。
3. 提供 MiMo 隔离凭证并跑 G03 MiMo；在 Windows/Linux/x86_64 跑完整门禁与安装包验收。
4. 下一阶段契约增强：持久化 operation ledger（command_id/fingerprint/unknown）与 runtime generation 展示；Attention/Needs You 只读派生；预算状态码收敛 4xx；修复 Playwright 冒烟退出滞留与 CLI bin 既有 clippy 警告。

**FINAL PASS：NO。正式发版：NO-GO。等待下一阶段授权。**
