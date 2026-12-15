# R4 · Orca 产品/交互对标报告（源码级）

对标对象：`https://github.com/stablyai/orca`（浅克隆源码审阅，不运行、不复制其产品形态）。MuxLayer 边界：CodeLeveler 是独立编码 Agent；MuxLayer 是网关 / 会话宿主 / 远程 Agent 工作台；MeshVia 是网络基础设施。不新增大型功能。

## 分类矩阵

| 能力域 | Orca 参考 | MuxLayer 状态 | 分类 | 本轮/后续 |
| --- | --- | --- | --- | --- |
| 会话协议（wire/version/schema） | `src/shared/agent-session/agent-session-wire.ts`、journal typed schema、version 兼容 | CodeLeveler wire 1.18，major 拒绝、minor 宽容；本轮补明确 Unsupported 错误 | 已有 + 本轮修复 | 保持原生协议，不在 MuxLayer 重造 journal |
| 运行时/宿主权威 | `execution-host/host-authority.ts`、`host-operation-ownership.ts`、`execution-host-registry.ts`、`host-instance-identity.ts` | 单机桌面/CLI 宿主；CodeLeveler runtime socket + generation fence | 已有 + 本轮补强 | 吸取代际 fencing 与操作归属；多宿主注册表列为下一阶段（当前非必需） |
| 多 Agent 状态 | `agent-status/live-agent-status-rows.ts`、`renderer-status-publication.ts`、mobile status shaping | Sessions/Sessions 页按来源读取 + CodeLeveler live snapshot；Agent Gateway 状态与 Manager 同步 | 已有 + 本轮修复 | 可吸收“状态派生单一来源”到下一阶段；本轮只修状态不一致 |
| Attention / Needs You | `renderer/src/attention/agent-attention-policy.ts`（muted、coordinator-only、bot news、surface admission、unread/ack、deliver-before/after 可见性） | 仅审批/澄清卡片与运行态提示，无统一 attention 策略引擎 | 值得吸收的契约（下一阶段） | 当前产品只有单机本地会话，不贸然引入完整 attention 策略；明确列为下一阶段候选 |
| Chat / Terminal 一致 | `native-chat/native-chat-types.ts`、steer marks、took-over notice、context usage summary | Sessions 原生历史与 live 视图融合、steer/submit/approval/clarify/interrupt 控件，本轮修投影 fence 与未知结果 | 已有 + 本轮补强 | 可参考 steer marks / took-over notice 的可见性语义做下一阶段 UI 细化 |
| 远程恢复 | `src/main/daemon`、provider-relay spool/replay/attachment；MuxLayer Remote 文档 phase0–2 | 远程工作台已有 CodeLeveler 会话控制与断线恢复测试；无 Orca 式常驻 relay daemon | 部分已有 / 下一阶段 | 不把 MuxLayer 重做成远程终端平台；保留 socket 控制层 |
| 移动伴侣 | `mobile-bridge`、`mobile-web-bundle` | 未实现 | 不适用（当前边界） | 下一阶段候选，非本轮 |
| CLI / UI 一致性 | shared contract + RPC | Rust 库被 CLI 与桌面共用；specta 生成 bindings；本轮修 desktop lib 后 bindings 漂移检查通过 | 已有 | 可增加 CLI/UI 共用命令契约测试到下一阶段 |
| Golden E2E 旅程 | `tests/e2e/golden-journeys/*.spec.ts`、stub agent | 新增 `scripts/golden_journeys.py`，真实 DeepSeek + 真实 Codex/Claude Code + 隔离 HOME/DB；UI 用 Vitest/Playwright mock 补状态截图 | 本轮新增 | 保持可重复；真实 CodeLeveler/多平台仍待补 |
| 组件夹具 | `renderer/src/component-fixtures/*`、Registry/Frame | Vitest + Testing Library 页面级 mock；Playwright mock Tauri IPC | 部分已有 | 如需大量视觉回归再引入 fixture registry，非当前优先 |
| 可靠性门禁 | ratchet/reliability gates、fixture tests、性能/崩溃验证 | `scripts/test-ci-local.sh`、clippy/fmt/audit、process owner 生命周期回归、session host contract tests | 已有 + 本轮增强 | 最新 RustSec 在线刷新与签名打包仍需 CI 环境 |
| 产品边界 | 完整多 Agent/远程/移动工作台 | MuxLayer 聚焦本地网关与会话控制 | 保持 | 不引入 workspace 编辑器、终端仿真、移动端等大型模块 |

## 建议（下一阶段，不在本轮实现）

1. **Attention 契约**：把审批/澄清/需要用户介入统一为只读派生状态，先做单一来源和未读状态，不做完整通知策略引擎。
2. **持久操作账本**：将 MuxLayer 内存操作记录持久化（至少 command_id + fingerprint + unknown 状态），补跨桌面重启的幂等。
3. **协议版本可见性**：在诊断面板显示 CodeLeveler protocol major/minor 与 runtime generation，便于升级排查。
4. **真实 E2E 扩容**：补 CodeLeveler 真机 attach/execute/log、多会话切换与 MiMo 凭证环境；Windows/Linux 当前未测。
