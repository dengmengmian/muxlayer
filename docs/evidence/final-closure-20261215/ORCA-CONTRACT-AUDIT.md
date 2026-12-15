# R2 · Orca 合约审计与 MuxLayer 会话宿主对照

基准：`stablyai/orca` 源码级审阅（`src/shared/agent-session`、`agent-status`、`execution-host`、`src/main/runtime`、`native-chat`、`daemon`、`src/renderer/src/attention`），只做合约对照，不照搬远程平台实现。CodeLeveler 仍是独立编码 Agent，MuxLayer 只做网关、会话宿主与远程工作台控制层。

## 身份与一致性矩阵

| 维度 | Orca 合约 | MuxLayer 现状（2.0.13） | 判定 |
| --- | --- | --- | --- |
| Host / Execution Host | `host-authority` + `execution-host-registry` 明确主机权威与执行宿主注册 | 单机桌面/CLI 进程为权威；CodeLeveler 通过本机 Unix socket 提供执行运行时 | 既有；不需要多宿主注册表 |
| Runtime 身份 / Generation | `host-instance-identity`、operation ownership 绑定 runtime fence | `Controller` 对每个 live session 维护 `generation`；重连递增；新增 `fetch_snapshot_fenced` + `update_if_current` 检查 generation+socket，旧快照无法覆盖新代际（测试 `stale_snapshot_response_cannot_overwrite_new_generation`） | 本轮修复；残余：generation 仅在内存，MuxLayer 重启后从 1 重新计数，无持久 runtime epoch |
| Agent 身份 | typed agent id + support matrix | `SessionRef { agent, native_session_id, namespace, project }`；移除按 project/substring 的模糊 `find_live`，仅精确 key 或唯一 agent+session 且空 namespace（测试 `find_live_does_not_cross_namespaces_or_projects`） | 本轮修复 |
| Session 身份 | journal identity + durable session id | 原生 session id + home/workspace namespace；不重写历史身份 | 既有 |
| Turn 身份 | journal turn opener / lifecycle / scope | 依赖 CodeLeveler 原生 turn；MuxLayer 不另造持久 turn id，仅投影 snapshot/event | 既有契约；无独立 turn 账本 |
| Operation 身份 | operation ledger `clientOperationId` + pending/unknown/succeeded/failed | 内存 `operations` 账本：`operation_key(session, command_id)`；`send` 优先使用客户端 `message_id` 作稳定 `command_id`，缺失则生成；approval/clarify 用确定性 id；interrupt 固定 session 级 key | 本轮补齐；残余：MuxLayer 账本不持久化，应用重启后未知操作只能依赖 CodeLeveler 侧 command receipt / 用户重试 |
| Payload 指纹 | 请求内容指纹，禁止同 id 不同载荷 | `operation_fingerprint`（SHA-256）覆盖操作类型、session、namespace、内容/答案；同 id 不同内容返回 `Conflict`（测试 `reused_message_id_with_different_content_is_rejected`） | 本轮补齐 |
| 幂等 / 重放 | 去重 + 不重复执行 | 已 Accepted 的同指纹操作直接返回已接受，不重发；CodeLeveler `deliver` 自身按 `command_id` 去重并持久 receipt | 既有 CodeLeveler 机制复用 + 本轮 MuxLayer 前向校验 |
| Outcome Unknown | 显式 unknown，禁止盲重试 | `OperationState::{InFlight, Accepted, Unknown}`；上游 `outcome_unknown` 后只查 fenced snapshot，并用用户消息 id/用户数/序列/最后用户文本证据对账；无证据保持 `OutcomeUnknown` 不重发（测试 `outcome_unknown_reconciles_from_snapshot_without_resent_send`、`outcome_unknown_without_snapshot_evidence_stays_unknown`） | 本轮补齐 |
| 事件游标 / 序列 | journal cursor epoch+sequence、gap 检测、可重放 | 使用 CodeLeveler snapshot `last_sequence` + 增量事件；`Projection::mark_gap()` 标记缺口；订阅先于 resync，减少事件缝隙 | 既有 + 本轮顺序调整；残余：无本地持久事件日志，跨重启重放依赖 CodeLeveler snapshot |
| 重连 / 重同步 | reconnect + journal replay | `follow` 循环断线重订阅并重新拉 snapshot；generation/socket fence 防旧连接污染 | 本轮修复 fence 与订阅顺序 |
| 协议版本 | 显式 wire 版本与兼容策略 | `leveler_wire` major/minor 1.18，宽容 minor；`map_wire` 将 `IncompatibleMajor` 映射 `ControlError::Unsupported` 并给出具体 major（测试 `incompatible_protocol_major_is_reported_unsupported`） | 本轮补齐明确错误；残余：桌面 UI 未单独展示协议 major/minor（仅在错误时暴露） |
| 审批 / 澄清未知结果 | 幂等答复 | 确定性 `appr_*`/`clar_*` command id；unknown 时检查 pending card 是否已消失再对账（测试 `approval_outcome_unknown_reconciles_when_pending_card_is_gone`） | 本轮补齐 |
| 运行时代码复用 | 原生 runtime / daemon 协作 | 复用 CodeLeveler 原生 Unix socket 协议、durable receipt、snapshot/event；MuxLayer 仅做 BFF/控制层，未重写模型执行器 | 保持边界 |

## 结论

- 本轮只修合约缺陷：漏洞级问题集中在 stale snapshot 覆盖、模糊会话匹配、未知结果重发、同 id 内容冲突、不兼容 major 静默失败、订阅/快照缝隙。
- 未引入 Orca 式常驻 daemon、远程执行宿主或持久事件日志；这些超出当前产品边界，列为下一阶段候选而非本轮必需。
- 残余风险已列明：内存 generation/账本、无跨重启事件游标、UI 无协议版本展示、CodeLeveler 原生 `submit_message` 无 message_id 时对账只能依赖快照证据。
