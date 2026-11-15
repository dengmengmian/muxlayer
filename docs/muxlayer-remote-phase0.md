# MuxLayer Remote · Phase 0 审计与技术验证

日期：2026-11-15  
MuxLayer：`main` `2514d3e`，v2.0.12，工作区在审计开始时干净。唯一工作树是本目录。并行分支 `codex/provider-catalog`（`507dfda`）没有并进本次工作树。  
CodeLeveler 源码：`/Users/mengmian/Develop/app/dengmengmian/CodeLeveler`，`HEAD c69967db`。本机安装的是 `leveler 1.0.27 (7185678f30de)`。该提交之后还有 7 个提交，`leveler-client-protocol`、`leveler-local-transport`、`leveler-runtime-host` 没有变化。现场实验打的是安装包，协议审计打的是这份源码。  
本轮没有改生产代码，没有发版，没有进入 Phase 1。探针在 `/tmp/muxlayer-phase0-*`，不在仓库里。

## 结论

MuxLayer 今天是本地模型网关，外加一个只读的 Agent 任务服务。它不是会话主机，也没有远程隧道。三个 Agent 的历史都能在不启动模型的情况下读到。只有 CodeLeveler 允许第二个客户端订上已经在跑的同一个 Runtime、同一个 Session，并看到同一次真实执行。Claude Code 和 Codex 的第二个进程不能订阅正在运行的执行；Codex 会明确拒绝第二个 writer。

| 判定 | 结果 |
| --- | --- |
| ARCHITECTURE AUDIT | PASS |
| SESSION DISCOVERY FEASIBILITY | PARTIAL |
| CODELEVELER NATIVE INTEGRATION | PARTIAL |
| CLAUDE CODE INTEGRATION | PARTIAL |
| CODEX INTEGRATION | PARTIAL |
| MULTI-CLIENT LIVE ATTACH | PARTIAL |
| PHASE 1 IMPLEMENTATION READINESS | READY |
| PHASE 2 IMPLEMENTATION READINESS | READY |

PARTIAL 的原因写在各节。Phase 1 可以开始做历史发现。Phase 2 可以按现有 Unix socket 协议接 CodeLeveler，但要把快照消息 ID 不稳定、审批没有在本轮打通，写进契约和测试，而不是当成已经证明的能力。

## 1. MuxLayer 现在的真实架构

SOURCE VERIFIED。两个网关是两个进程、两套状态，由 `src-tauri/src/app/gateway_manager.rs` 按顺序拉起。一个失败不挡住另一个。注释写明不合并业务。

| 平面 | 进程 | 做什么 | 不做什么 |
| --- | --- | --- | --- |
| Model Gateway | Desktop 进程内 HTTP，或 `agentgate-serve serve` | OpenAI / Anthropic / Gemini 兼容代理、路由、SSE、请求日志 | 不持有 Agent 会话，不执行工具 |
| Agent Gateway | 独立进程 `agentgate-serve agent-service` | 把只读任务交给它自己拉起的 Codex app-server 或 `claude --print` | 不附着用户已经打开的 CLI，不审批，不允许 `execute` |

产品名是 MuxLayer。Cargo 包名仍是 `agentgate`，标识符 `com.mengmian.agentgate`。CLI 二进制是 `agentgate-serve`。数据目录新装用 `~/.muxlayer`，旧库存在时继续用 `~/.agentgate`。

### 1.1 Agent Gateway

已注册的执行 Agent 只有两个，发现成功才注册。发现顺序：用户保存的绝对路径、`AGENTGATE_CODEX_BIN` / `AGENTGATE_CLAUDE_BIN`、`PATH`、常见安装目录。

| id | 进程 | 权限 | 继续 | 取消 | 恢复 |
| --- | --- | --- | --- | --- | --- |
| `codex-native` | 服务拉起的 `codex app-server --listen stdio://` | 只读。`approval_policy=never`，`sandbox=read-only`。客户端发起的 tool/approval RPC 回 `-32601` | `thread/resume` | `turn/interrupt` | 重启后可用 `thread/read` 对账；只有官方确认完成且回答完整才升级 |
| `claude-code` | 每一轮新起 `claude --print` | 只读。`--permission-prompts none`，需要审批的动作直接被拒绝 | 下一轮加 `--resume` | 杀掉这一轮进程。没有 interrupt RPC | `reconcile` 固定返回无法查证，任务保持 `interrupted`，不重跑 |

`PermissionMode::Execute` 直接 `UnsupportedPermission`。

Session 是这个服务自己的任务会话，不是三个 Agent 的原生会话注册表。

- ID：`uuid v4`（`agent_gateway/service.rs` 的 `id()`）。Codex 的 thread/turn id 来自 app-server。Claude 的 thread id 由服务再生成一个 UUID，再交给 `--resume`。
- 存储：CLI 数据目录里的 `agentgate.db`，表 `agent_sessions`、`agent_tasks`。写穿。重启时非终态改成 `interrupted`。
- 事件：没有订阅。Adapter 事件写进 `events_json`，每 25 条刷一次。客户端用 `agent_status` 拉。
- 多连接：IPC 可以同时 accept，共享同一个 `AgentService`。断线后任务继续。没有广播。
- IPC 方法：`hello`、`agent_list`、`agent_run`、`agent_continue`、`agent_status`、`agent_session`、`agent_cancel`、`service_shutdown`、`service_status`。没有 `session.list`，没有 `subscribe`。
- 认证：32 字节 token，`0600` 文件，连接先 `hello`。目录 `0700`。
- Socket：`{数据目录}/agent-service/agent-service.sock`。路径超过 100 字节时改到临时目录。

MCP 把 CodeLeveler / Pi 接成这个任务服务的客户端，不是把它们注册成 Agent。Desktop 用对方自己的 CLI 写入 `muxlayer` MCP 条目，命令是 `agentgate-serve mcp-agent`。CodeLeveler 另有一条互不相关的模型接入：`tools/codeleveler.rs` 把 `~/.leveler/config.toml` 指到 Model Gateway 的 OpenAI Chat。

### 1.2 另外两套名叫 session 的东西

它们都不是 Agent 会话控制。

| 模块 | 实际职责 |
| --- | --- |
| `gateway/session_store.rs` | Responses/Chat 的历史轮次缓存。L1 内存，L2 `{token目录}/sessions.db`，键是 `response_id` |
| `gateway/session_affinity.rs` | 进程内哈希，把首条用户文本加工具签名绑到 provider，用来提高 prompt cache 命中率 |
| `session_sync/` | 每小时扫 Claude / Codex / Gemini 的本地日志，把 token 用量写入 `request_logs`，`source` 为 `claude_session` / `codex_session` / `gemini_session`。不连接 Agent，不取消，不恢复 |

`get_session_conversation` 会读 Claude/Codex 的 jsonl。那是日志页的用量会话，不是控制面。

Model HTTP 默认 `127.0.0.1:9090`。公开的只有 `GET /health`。模型接口要本地 token。模型响应可以是 SSE。仓库里没有 WebSocket 服务端，没有 Tunnel、Relay、设备注册表。

Desktop 路由 `/gateway` 与 `/agent-gateway`。关闭 Desktop 不停止 Agent Service。

## 2. 复用矩阵

| 现有模块 | 已有能力 | 直接复用 | 要扩展 | 缺失 |
| --- | --- | --- | --- | --- |
| Model Gateway | 本地模型代理、SSE、请求日志、本地 token | 继续做模型接入。Remote 不走这条线执行 Agent | 无 | 它不是会话主机 |
| Agent Gateway `AgentService` | 任务状态机、写穿、重启对账、单实例锁、IPC token | 只读审计任务继续留在这里 | 不要把 Remote 会话塞进 `agent_run`。这个服务会自己再拉起 Codex/Claude，变成第二个执行者 | 会话列表、订阅、审批、附着外部进程 |
| `agent_gateway/codex.rs` | app-server 的 initialize、`thread/start`、`thread/resume`、`turn/start`、`turn/interrupt`、`thread/read` | 做 Codex adapter 时沿用这组方法和换行 JSON-RPC | 补 `expectedTurnId` 的 `turn/steer`、审批请求、多客户端策略 | 不附着 Desktop 已经打开的 app-server |
| `agent_gateway/claude.rs` | `claude --print` / `--resume`，杀进程即取消 | 受管的非交互会话可以沿用 | 交互式 TTY、权限审批、运行中追加 | 不能接管已经在终端里的 Claude |
| `session_sync` | 知道三个客户端的历史文件位置和用量字段 | 发现器可以复用路径规则 | 要补标题、cwd、消息分页、生命周期。现在只抽 token | 不判断进程是否还在跑 |
| `tools/codeleveler.rs` | 改模型 provider 配置 | 与 Remote 无关，保持不动 | 无 | 不发现、不连接 Runtime |
| CodeLeveler MCP 配置写入 | 把 MuxLayer 配进 CodeLeveler | 只读审计入口可以留着 | 不把这条 MCP 当成 Remote 数据面 | 无 |
| IPC / SQLite / 日志 | 本地单实例、token、`agentgate.db` | Host 的本地状态可以放同一数据目录的新表 | 事件推送不能靠现在的 25 条刷盘 | 无 Host/Device 表，无 Tunnel |

禁止把 Model Gateway 的 `sessions.db` 或 `request_logs.session_id` 当成统一会话主键。三套 ID 空间互不相通。

## 3. CodeLeveler 原生协议

SOURCE VERIFIED，除非另标。

旧手机栈已退役。`e40f02b0` 删除了 `apps/leveler-mobile`、`crates/leveler-remote-agent`、`crates/leveler-remote-protocol`、`services/leveler-relay`。HEAD 上这四条路径不存在。`docs/releases` 里还有旧名字，那是历史发布记录。

保留的三个 crate 都在 workspace 里。协议类型的真名是 `ClientCommand`、`RuntimeEvent`、`UiSessionSnapshot`。`ClientKind` 在 `leveler-local-transport`，不在 client-protocol。`ClientOrigin` 只定义了 `Local` / `Remote { device_id }` / `RemoteTimeout`，仓库里没有第二处调用方。它是来源标签，不是授权。

### 3.1 怎么发现、怎么连接

- Home：`$LEVELER_HOME`，否则 `~/.leveler`。
- 历史库：`state/projects/<slug>/sessions.db`，或 `state/no-workspace/sessions.db`。项目目录里的 `.repository-root` 记下仓库路径。
- Socket：`run/sockets/<hash>.sock`。`hash` 是仓库绝对路径 SHA-256 的前 8 字节。无工作区时哈希字符串 `no-workspace`。`leveler serve --socket` 可以覆盖。
- Unix socket：`0600` 加 `<path>.lock` 的 `flock`。没有 token。这就是信任边界。
- TCP：只有 `leveler serve --tcp` 才听。第一帧是 token。`transport_trusted=false`，`AutoApprove` 会被拒绝。TUI 和 Desktop 拉起的 daemon 不带 `--tcp`。
- 帧：大端 `u32` 长度 + JSON `ProtocolEnvelope`。版本 `{major:1, minor:18}`。major 不同直接拒绝。上限 64 MiB。一次连接一个请求；`Subscribe` 保持长连接。默认请求超时 30 秒。
- 没有官方的非 Rust SDK。帧是普通 JSON，本轮 Python 客户端连上了安装包。语言绑定不是阻断项。版本绑定是：客户端必须带 major 1，并声明 `optional_workspace`，否则没有主工作区的 runtime 会拒绝。

`WireRequest` 是传输层私有枚举，不是 `ClientCommand`。MuxLayer 要自己实现这一层，或者以后让 CodeLeveler 导出一个稳定的客户端库。现在没有可以链接的 C ABI。

### 3.2 会话与多客户端

创建会话只插一行，不启动模型。模型从 `SubmitMessage` / `RunGoal` / `ResumeTask` / `ConfirmPlanToGoal` 的 admit 开始。

一个 daemon、一个 SQLite、一个 `ActiveTurns`。每个 session 同时只有一个主 turn。全局容量 4。任何已经连上的客户端都可以对同一个 `session_id` 发输入、steer、取消、审批。没有「当前连接才是写者」。

仲裁是会话级的：

- 已有主 turn 时，再 admit 会得到 `session already has an active turn`。
- `SteerCurrentTurn` 先把输入写成持久行再 ACK。turn 还在就注入下一轮；已经结束就开新 turn。相同 `message_id` 不另起一行。
- `RunGoal { require_new_turn: true }` 拒绝挤进别人的 turn。
- 审批从 map 里 `remove`。第二个答案得到 already resolved。
- 设置类命令必须带观察过的 snapshot version，冲突则 `version conflict: resync required`。
- `Quit` 在 socket 上被拒：只有 runtime owner 能关 daemon。
- 订阅滞后 `Lagged` 会关掉连接，让客户端用新快照重接，不静默丢事件。
- 重连后按 `UiSessionSnapshot.last_sequence` 接事件。瞬时 delta 不重放，终态以快照为准。

`apps/leveler-desktop/scripts/acceptance.mjs` 证明的是：隔离 `LEVELER_HOME`、真实 provider、Electron 关掉窗口后同一个 daemon pid 还在，重开后同一 session 的消息还在。它不证明第二个独立协议客户端。本轮实验补了这一段。

CodeLeveler 已有 `ListForeignSessions` / `ImportForeignSession`，能只读列出 Claude Code 和 Codex 的本地会话，再导入成一个新的 CodeLeveler 会话。导入不把源 Agent 的进程变成执行者。MuxLayer 不能把这个导入当成接管，也不能依赖它来发现会话，否则发现 Claude/Codex 会反过来依赖 CodeLeveler Runtime。

### 3.3 实验

隔离目录：`LEVELER_HOME=/tmp/muxlayer-phase0-cl/home`，仓库 `/tmp/muxlayer-phase0-cl/repo`，socket `/tmp/muxlayer-phase0-cl/home/probe.sock`。配置从用户 home 复制进来供真实模型使用，实验结束后已删除该副本。没有改 `~/.leveler` 里的原会话。证据：`/tmp/muxlayer-phase0-cl/evidence.json`。

#### 实验 A · 只读历史

LIVE VERIFIED。对 `~/.leveler/state/projects/*/sessions.db` 用 SQLite `mode=ro`。没有启动 `leveler serve`，没有发模型请求。

| 仓库 | sessions | messages | turns |
| --- | ---: | ---: | ---: |
| CodeLeveler | 59 | 1954 | 106 |
| devorder | 4 | 382 | 18 |
| flowledger-20261112 | 2 | 927 | 11 |
| deepseek-harness | 4 | 61 | 6 |
| 无 `.repository-root` 的 5 个目录 | 各 1 | 13–23 | 各 1 |

CodeLeveler 这个库的状态分布：completed 29、created 19、failed 3、interrupted 8。collaboration：chat 57、goal 2。最近一条样本 id `34f7ce69-82ea-4a4f-bc0f-1d5e48ec2ef4`，status `interrupted`。消息行是 `{role, content}`，role 在抽查的前 400 行里是 user / assistant / tool。持久身份是表的整型 `id` 加 `ordinal`，不是快照里的 UUID。

`dogfood-8cad9d7ffee3e98e/sessions.db`（约 15 MB）`mode=ro` 打开失败：`unable to open database file`。稍后 `lsof` 没有占用者。原因未查清，不把它说成损坏。发现器必须把这种库标成不可读，而不是跳过或当成空。

`leveler sessions list` 的实现是打开 SQLite 打印，不 admit turn。本轮没有用它去扫用户库，避免写锁。只读 SQL 已经够证明历史可读。

#### 实验 B · 独立客户端接入

LIVE VERIFIED。

- daemon pid `49454`，runtime id `3b1d0794-4f5a-49e3-a8d3-0c12e15d64ee`，版本 1.0.27，revision `7185678f30de`。
- `ping` → ack。`runtime_info` 返回 pid、health、`accepting_work`。
- `create_session_identified` 得到 session `2dbd5a46-e99b-4f83-a7f7-4731622db904`。mode `request_approval`，collaboration `chat`。创建时 `active_turns=0`。
- 订阅后 `submit_message`，内容要求只回 `PHASE0-PONG-CL-bb0790f8`。订阅端收到 `assistant_text_delta`，文本里含该标记，随后 `turn_answered`。这是模型输出，不是 RPC ack。

#### 实验 C · 两个客户端，一次执行

LIVE VERIFIED。

- Client A、Client B 都 `subscribe` 同一个 session。
- 输入从另一条短连接发出。
- 两边都收到同一串事件类型，都含标记，`last_sequence` 都是 15。
- 全程只有一个 `leveler serve`（pid 49454）。
- `tasks` 只有一行，id 等于 session id，`owner_epoch=3`，`owner_runtime_id` 为空。
- `turns` 最终 3 行：两条 `completed`（应答和 steer），一条 `interrupted`（下面的取消）。没有第二个执行实例。

#### 实验 D · 取消、steer、审批、重连

| 能力 | 结果 | 证据 |
| --- | --- | --- |
| 运行中取消 | LIVE VERIFIED | `run_command` / `sleep 20`，call id `call_00_xbo9nuqmp6ika5mfyuedrf0t`，risk `workspace_write`。`tool_call_finished` 的 stop 是 `confirmed`，preview 为 command was cancelled。turn 行 status `interrupted`。快照 `task_terminal.outcome=interrupted`，sequence 44 |
| 空闲时 steer | LIVE VERIFIED | `steer_current_turn` 带 `message_id=steer-PHASE0-PONG-CL-bb0790f8`。没有正在跑的 turn，runtime 按协议开了新 turn，订阅端看到 `STEER-` 标记。这个 message id 在随后的快照里保持不变 |
| 运行中 steer | NOT VERIFIED | 没有在工具还在跑的窗口里打出一次独立的 steer。空闲 steer 不能算运行中注入 |
| 审批往返 | NOT VERIFIED | 协议有 `ApprovalRequested` / `ApprovalDecision`。`request_approval` 对 workspace write 自动放行，对 network 才要审批（`approval.rs` 的 `request_approval_asks_for_network_not_workspace_writes`）。sleep 因此没有提示。再要求模型 `curl https://example.com` 时，模型用文字答完，没有发出网络工具，也就没有审批事件。不能把「没弹审批」说成协议没有审批 |
| 澄清 | NOT VERIFIED | 协议有 `ClarificationRequested` / `AnswerClarification`。本轮没有逼出一次真实澄清 |
| 断线重连 | PARTIAL | 关掉订阅再订上，新快照的 `last_sequence` 仍可读，session 还是同一个。连续两次快照的 `messages[].id` 除了客户端提供的 steer id 以外都变了 |

快照 ID 不稳定是源码行为，不是探针读错。`interactive.rs` 的 `ui_message_at`：有 input journal id 就用它，否则 `MessageId::new(new_uuid_string())`。历史消息如果没挂上 input id，每次 `snapshot` 都是新 UUID。多客户端不能用这个字段做去重。稳定的是：session id、`last_sequence`、客户端自己传入的 `message_id`、事件日志的 `events.sequence`。

daemon 已停。隔离 home 里的 `config.toml` 已删。

### 3.4 十个问题

| # | 问题 | 结论 |
| --- | --- | --- |
| 1 | MuxLayer 能否作为独立客户端连接已运行的 Runtime | 能。Unix socket + 长度前缀 JSON。本轮 Python 客户端就是这样连的。LIVE VERIFIED |
| 2 | 如何发现地址 | `Layout::socket_path`：home + 仓库路径哈希。没有 `LEVELER_SOCKET`。`--socket` 和 `--ready-json` 是显式覆盖。SOURCE VERIFIED |
| 3 | 如何识别正在运行的 Session | 连上之后 `RequestSessionListFor`，本轮收到 `session_list`，status `running`。文件时间不能代替这个。`runtime_info.health.active_turns` 表示 daemon 是否有 turn。LIVE VERIFIED |
| 4 | 如何读历史 | 不启动 daemon：只读 `sessions.db`。已启动：`RequestSessionList` 只读库，不开模型。LIVE + SOURCE |
| 5 | Snapshot 和 Event | `Snapshot` 请求返回 `UiSessionSnapshot`。`Subscribe` 先 ack，再推 `WireResponse::Event`。LIVE VERIFIED |
| 6 | 输入、steer、cancel、审批、澄清 | 输入、空闲 steer、cancel 已打通。审批和澄清只有协议，本轮没有打通真实往返 |
| 7 | TUI、Desktop、MuxLayer 能否同时连 | 协议允许多个订阅者。本轮是两个独立协议客户端，不是 TUI 进程加 Desktop 进程。外推到那两个官方 UI 是 SOURCE，不是本轮 LIVE |
| 8 | 写仲裁 | 无连接级写锁。一个 session 一个主 turn。steer 注入或排队。审批先到先得。SOURCE VERIFIED，双客户端共看一次执行是 LIVE |
| 9 | Runtime 退出、重启、断线 | 断线后重订阅，用快照补。daemon 退出后 socket 消失；客户端的 `RuntimeReviver` 可以再拉起，本轮没有测自动拉起。TCP token 不会出现在 Unix 模式 |
| 10 | 版本和语言 | major 必须是 1。安装包 minor 18 与当前这三个 crate 的源码一致。JSON 足够，不必等 Rust SDK。非 Rust 客户端要自己跟上 additive 的 minor |

## 4. Claude Code

安装：`/Users/mengmian/.local/bin/claude`，Claude Code 2.1.325。  
`@anthropic-ai/claude-agent-sdk@0.1.77` 只作为 `oh-my-claude-sisyphus` 的依赖装在 nvm Node 25 里，不是全局 CLI。CLI 的 `--print` 日志把自己标成 `query_source: sdk`。本轮现场跑的是 CLI 2.1.325，没有另起一份 0.1.77 的 Node SDK。两者版本差是后续 adapter 的风险。

用户机器上当时有 4 个 Claude 交互进程，其中一个 cwd 是 CodeLeveler 且 status `busy`。本轮没有 `attach`、没有 `--resume` 它们。

### 4.1 历史

LIVE VERIFIED，只读。`~/.claude/projects/` 有 36 个项目目录、238 个顶层 `*.jsonl`。全树 jsonl 296 个，含嵌套文件。

一条真实文件：`~/.claude/projects/-Users-mengmian-Develop-app-dengmengmian-codeleveler/3efe8c73-2191-4926-8dad-dda8c2605629.jsonl`。`sessionId` 就是文件名。记录里有 `cwd`、`gitBranch`、`timestamp`、`aiTitle`。抽到的 type 包括 `user`、`assistant`、`system`、`attachment`、`file-history-snapshot`、`ai-title`。工具调用在 assistant 消息的 content 里，不需要启动 Agent。读文件不会启动进程。

官方 Remote Control（`--remote-control`）和云会话（`--cloud`）是 Claude 自己的产品能力。本轮没有调用，也不能把它们当成第三方 API。

### 4.2 执行

隔离仓库 `/tmp/muxlayer-phase0-claude/repo`。

| 步骤 | 结果 |
| --- | --- |
| `claude -p --output-format stream-json --permission-mode plan` | LIVE。session `1a626032-63be-4ab9-962b-b6d6dea05abd`。assistant 文本含 `PHASE0-PONG-CC`。事件里有 `assistant` 和 `result/success`。stderr 有 `unrecognized_model: deepseek-v4.1-flash-1017`，输出仍然完成 |
| 同一 id `--resume` 再一轮 | LIVE。session id 不变。第二轮文本含 `PHASE0-RESUME-CC`，这一轮的 stdout 没有重放上一轮标记 |
| 流式 | LIVE。stdout 是一行一个 JSON，含 assistant 文本增量所在的消息，不是等进程结束才有唯一一行 |
| 权限审批 | NOT VERIFIED。plan / bypass 都绕过了人工审批。没有观察到一次 `permission` 请求再由外部 resolve |
| 澄清 | NOT VERIFIED |
| 中断 | NOT VERIFIED 为协议中断。`--print` 是一次性进程，MuxLayer 现有实现靠杀进程。本轮没有单独再杀一次来复述这件事 |
| 运行中追加 | NOT SUPPORTED 为结构化 steer。`--print` 没有 steer RPC |

### 4.3 实时接管

LIVE VERIFIED 的边界，不是成功的接管。

1. 在隔离仓库启动 `claude -p --dangerously-skip-permissions`，session `8166388b-15ae-4616-9cb0-cf2088e8948d`，pid `97554`。
2. 进程仍是 busy 时，另一个 `claude -p --resume` 同一 id 退出码 0，stdout 含 `CONCURRENT-CC`。它的首条事件是 `task_notification`：background shell didn't finish before the previous session ended。
3. `claude agents --json --cwd` 在第二进程已经退出后，仍只列出 pid `97554` 为 busy。两个 stdout 各含自己的标记，不含对方的标记。
4. 之后第一进程也写出了 `SLOW-DONE` 并退出。同一 jsonl 被两个进程写过。

这是两个执行者碰同一个会话文件，不是共享订阅。`claude attach <id>` 是官方 CLI 把后台会话接到当前终端，不是给第三方的控制套接字。普通终端里已经在跑的 Claude，第三方不能结构化接管。

`--bg` 在这个未信任的临时目录里失败：`Workspace not trusted`。`-p` 不走这道门。托管会话和交互式信任是两套门。

Managed PTY：本轮没有做。CLI 的 attach 是终端级。不能靠解析画面得到审批或完成状态。

## 5. Codex

三套二进制同时存在：

| 路径 | 结果 |
| --- | --- |
| `PATH` 上的 nvm `codex` | 启动失败。`codex-darwin-arm64` vendor 二进制 ENOENT。MuxLayer 若先命中 PATH，会把 Codex 判成不可执行 |
| `/opt/homebrew/bin/codex` | `codex-cli 0.162.1`。本轮实验用的是这个 |
| ChatGPT.app 里的 Codex CLI | 用户 Desktop 正在跑 `app-server`（当时 pid `77672`）。历史文件里的 `cli_version` 是 `0.167.0-alpha.4.1`，originator `Codex Desktop` |

本轮没有连接 Desktop 的 app-server，没有开 `enable-remote-control`，没有 resume 用户已有 thread。

### 5.1 协议

SOURCE VERIFIED，来自 0.162.1 的 `codex app-server generate-json-schema --experimental`，输出在 `/tmp/muxlayer-phase0-codex-schema`。

和 Remote 直接相关的方法包括：`thread/list`、`thread/read`、`thread/start`、`thread/resume`、`thread/loaded/list`、`turn/start`、`turn/steer`、`turn/interrupt`，以及通知 `thread/started`、`turn/started`、`turn/completed`、`item/agentMessage/delta`、`item/commandExecution/requestApproval`、`item/fileChange/requestApproval`、`item/tool/requestUserInput`。

没有 `thread/subscribe`。事件只出现在持有该 thread 的那条 app-server 连接上。`turn/steer` 的必填字段是 `threadId`、`input`、`expectedTurnId`。`expectedTurnId` 必须等于当前活动 turn，否则失败。

stdio 是换行 JSON-RPC，也是 MuxLayer 今天用的传输。`unix://` 在本机上 accept 后立即 EOF，没有 JSON。`ws://127.0.0.1:8765` 能听，`/readyz` 返回 200 空体；不带 token 的 WebSocket 握手是 403。localhost WebSocket 不是免认证的多客户端总线。

### 5.2 历史

LIVE VERIFIED，只读文件。`~/.codex/sessions` 下 9 个 `rollout-*.jsonl`。最新一条 id `01a1d9a9-0090-7b60-8284-4aad99915f3d`，cwd 是 CodeLeveler，timestamp `2026-11-14T10:44:54.060Z`。前 300 行的 type：`session_meta`、`event_msg`、`response_item`、`turn_context`、`token_usage_record`。`event_msg.payload.type` 抽到 `task_started`、`item_completed`、`token_count`、`task_complete`。读文件不启动 app-server。

文件更新时间不能说明 thread 仍在执行。Desktop 的 app-server 才是运行态的来源，而它不是我们能随意附上的第三方接口。

### 5.3 执行和第二个 writer

隔离 `CODEX_HOME=/tmp/muxlayer-phase0-codex/home`，仓库 `/tmp/muxlayer-phase0-codex/repo`。auth 副本只用于这次进程，实验后已删除。证据：`/tmp/muxlayer-phase0-codex/evidence.json`。

LIVE VERIFIED：

- `initialize` 的 userAgent：`muxlayer-phase0/0.162.1`。
- `thread/start` → thread `01a1dde2-1f35-7681-9b56-1ccac9838a74`。
- `turn/start` → turn `01a1dde2-1f6b-7ee3-a0f8-9b63c5f9fa0c`。通知含 `item/agentMessage/delta` 和 `turn/completed`。拼接文本含 `PHASE0-PONG-CX`。
- 同一进程上的第二个 `turn/start` 得到 turn `01a1dde2-35d8-75b2-9314-658e9f42e9f7`。
- 另一个 app-server 进程 `thread/resume` 这个 id，RPC `-32600`：`thread ... already has an active writer`。stderr：`thread-store conflict`。这个进程没有收到 delta。
- `turn/interrupt` 对第二个 turn 的 RPC 没有 error。随后的通知尾部仍是 `turn/completed`，没有单独看到一个 cancelled 终态，也没有审批请求。模型这次同样没有进入一个可观察的长时间命令。中断 RPC 被接受；「正在跑的命令被取消」这次没有钉死。
- `turn/steer` 不带 `expectedTurnId` 被拒：`missing field expectedTurnId`。带上正确 turn id 的成功注入：NOT VERIFIED。

单写者是 Codex 的真实规则，不是缺失功能。Resume 历史 thread 不等于接管另一个仍持有 writer 的进程，更不等于接管 Desktop 里那个 0.167 的 app-server。

## 6. 能力矩阵

状态只使用规定的七种。

| 能力 | CodeLeveler | Claude Code | Codex |
| --- | --- | --- | --- |
| 不启动 Agent 而发现历史 | LIVE。只读 `sessions.db`。一个库打不开 | LIVE。`~/.claude/projects/*/*.jsonl` | LIVE。`~/.codex/sessions/**/rollout-*.jsonl` |
| 原生 session id | LIVE。UUID。样本 `2dbd5a46-e99b-4f83-a7f7-4731622db904` | LIVE。文件名 UUID。样本 `1a626032-63be-4ab9-962b-b6d6dea05abd` | LIVE。thread id `01a1dde2-1f35-7681-9b56-1ccac9838a74` |
| 项目 / cwd / 时间 | LIVE。`.repository-root`、`created_at`、`updated_at` | LIVE。目录名可还原路径，记录里有 `cwd`、`timestamp` | LIVE。`session_meta.cwd`、`timestamp` |
| 分页读历史 | PARTIAL。SQL 按 `ordinal` 可分页。没有现成的 Host API | PARTIAL。jsonl 按行读。大文件要按偏移，不能整文件进内存 | PARTIAL。同上。`thread/read` 是运行中的协议读，不是离线分页 |
| 区分 user / assistant / tool | LIVE。消息 `role` | LIVE。jsonl `type` 和 assistant content | PARTIAL。`response_item` / `event_msg` 分得出，本轮没有做完整分类器 |
| 新建会话 | LIVE | LIVE。`--print` 新 id | LIVE。`thread/start` |
| 恢复历史 | SOURCE。`OpenSession` / `ResumeTask`。本轮新会话上做了重连，没有重开用户旧会话 | LIVE。`--resume` 同一 id 的第二轮 | PARTIAL。writer 空闲时的 resume 没有在杀进程后单独再测。writer 占用时 resume 被拒，这是 LIVE |
| 真实流式 | LIVE。`assistant_text_delta` | LIVE。stream-json | LIVE。`item/agentMessage/delta` |
| 多轮 | LIVE。应答之后 steer 开了下一轮 | LIVE。resume 第二轮 | LIVE。同一 thread 的第二个 turn id |
| 审批 | NOT VERIFIED 为往返。协议和策略 SOURCE 都在 | NOT VERIFIED。本轮绕过了提示 | NOT VERIFIED。方法在 schema 里。本轮没有收到 `requestApproval` |
| 澄清 | NOT VERIFIED | NOT VERIFIED | NOT VERIFIED。schema 有 `item/tool/requestUserInput` |
| 取消 | LIVE。工具调用被取消，turn `interrupted` | NOT VERIFIED 为本轮新证据。现有 MuxLayer 实现是杀进程，SOURCE | PARTIAL。`turn/interrupt` RPC 成功，终态没有单独钉成 cancelled |
| 运行中 steer | NOT VERIFIED | NOT SUPPORTED。`--print` 没有这个 RPC | PARTIAL。缺 `expectedTurnId` 被拒。成功路径 NOT VERIFIED |
| 多客户端看同一次执行 | LIVE。两个订阅者，一个 daemon，一行 task | NOT SUPPORTED。第二个 `--resume` 是另一个执行 | NOT SUPPORTED。第二个进程被 active writer 拒绝 |
| 接管普通终端里已经在跑的进程 | NOT SUPPORTED。必须连它的 Runtime socket。没有 Runtime 就没有结构化控制 | NOT SUPPORTED | NOT SUPPORTED。不能把 App Server resume 说成接管任意 `codex` CLI |
| 只靠文件 mtime 判断仍在执行 | NOT SUPPORTED | NOT SUPPORTED。`claude agents --json` 才有 pid 和 status，而且只覆盖本 CLI 知道的进程 | NOT SUPPORTED |

## 7. 历史、恢复、接管

三件事不是一回事。

| | 历史发现 | 历史恢复 | 实时接管 |
| --- | --- | --- | --- |
| 含义 | 列出已落盘的会话，不启动模型 | 用原生 id 开一个新的执行者，接着旧记录跑 | 订上唯一的那个正在跑的执行者 |
| CodeLeveler | 只读 SQLite | `OpenSession` 读快照；`ResumeTask` 才继续任务 | 订同一个 daemon 的同一个 session。本轮已发生 |
| Claude Code | 读 jsonl | `--resume` / SDK `unstable_v2_resumeSession` 再起一轮 | 没有第三方订阅。第二个 resume 会再跑，不共享事件 |
| Codex | 读 rollout，或向空闲的 app-server `thread/list` | `thread/resume` 在没有 writer 时成为新的 writer | 有 writer 时显式冲突。事件不广播给第二个进程 |

运行态只能来自：CodeLeveler 的 runtime health / session list，Claude 的 `agents --json` 进程表，Codex 的持有 writer 的那条连接或 `thread/loaded/list`。文件 mtime 一律不够。

## 8. Session Discovery 设计

这是 Phase 1 的契约，本轮不实现。

### 8.1 身份

```
(device_id, agent, native_session_id, namespace)
```

| 字段 | CodeLeveler | Claude Code | Codex |
| --- | --- | --- | --- |
| agent | `codeleveler` | `claude-code` | `codex` |
| native id | `sessions.id` | jsonl 的 `sessionId` | `session_meta.id` |
| namespace | `LEVELER_HOME` + 项目状态目录名 | `~/.claude` + 项目目录名 | `CODEX_HOME`（默认 `~/.codex`）+ rollout 相对路径的稳定键 |

`device_id` 第一版是本机一个持久 UUID，放在 MuxLayer 数据目录，不放进 Agent 的目录。重新扫描用这四元组 upsert。禁止用标题或路径单独当主键。

### 8.2 索引字段

| 字段 | 来源 | 缺失时 |
| --- | --- | --- |
| title | CodeLeveler：goal 的首行。Claude：`aiTitle` 或首条用户文本。Codex：首条用户文本或文件名 | `unknown` |
| cwd | `.repository-root` / jsonl `cwd` / `session_meta.cwd` | `unknown` |
| native id | 上表 | 没有 id 的文件不入库 |
| created_at / updated_at | 表字段或文件内 timestamp。不用文件 mtime 冒充会话时间 | `unknown` |
| agent | 扫描器自己知道 | 必填 |
| 最后消息摘要 | 最后一条 user/assistant 的截断。不复制全文 | `unknown` |
| 原生能力 | 静态能力表，按 agent 而不是按会话猜 | 见第 6 节 |
| 生命周期 | 只有拿到运行面证据才写 `running`。否则 `unknown` 或历史库里的 status | 禁止用 mtime |

原生库是唯一全文真相。索引只存身份、摘要、偏移和能力。不批量复制历史，不写回原始文件。

### 8.3 扫描

- 启动时扫三个根。CodeLeveler 用 SQLite `mode=ro&immutable=1` 失败时再试 `mode=ro`。仍失败则该项目标记 `unreadable`，保留上次成功的索引并标上一次错误。
- 增量：记录文件大小、mtime、inode。未变则不解析。变了则从上次字节偏移补 jsonl。SQLite 用 `updated_at` 或 `rowid` 水位。
- 新文件出现在下一轮扫描，Phase 1 用短间隔轮询。不监视 Agent 进程内部。
- 历史按需分页。单页上限固定，调用方拿游标。
- 坏行跳过并计数。整个文件不可读则会话为 `unreadable`，不伪造空会话。
- 文件消失：索引标 `missing`，不物理删除用户数据。

### 8.4 状态词

索引里只允许这些词，而且每个词有单独的证据位：

| 词 | 何时可以写 |
| --- | --- |
| 可发现 | 身份键已解析 |
| 可读取 | 至少一页历史读成功 |
| 可恢复 | 该 Agent 的恢复 API 在能力表里为真，且文件可读。这不等于现在就能接管 |
| 正在运行 | CodeLeveler runtime、Claude agents、或 Codex writer 的正向证据 |
| 可实时接管 | 仅 CodeLeveler：socket 活着且 session 属于这个 runtime。Claude/Codex 在 Phase 1 恒为假 |
| 受管会话 | MuxLayer 自己创建并仍持有执行者 |
| 仅终端级 | 知道有个 TTY 进程，但没有结构化协议。Phase 1 可以不展示这类 |
| 未知 | 没有运行面证据。这是历史会话的默认值 |

## 9. Session Controller 设计

Phase 1 只做 list/read。下面是 Phase 2 之后的控制面，避免和 Agent Gateway 的 `agent_run` 混名。

建议方法名，沿用现有 IPC 的蛇形风格，但是新的一组：

| 方法 | 作用 |
| --- | --- |
| `session.list` | 索引分页 |
| `session.read` | 按原生 id 分页读历史。不启动执行者 |
| `session.create` | 创建一个受管执行者 |
| `session.attach` | 订上已有执行者。做不到就返回明确错误，不另起一轮冒充成功 |
| `session.resume` | 从历史启动一个新的执行者。响应里标明这是 resume，不是 attach |
| `session.snapshot` | 当前结构化快照 |
| `session.subscribe` | 从游标之后推事件 |
| `turn.submit` | 新的用户输入 |
| `turn.steer` | 注入当前 turn。Agent 不支持则是方法级错误 |
| `turn.interrupt` | 取消当前 turn |
| `approval.resolve` | 回答一次待审批 |

规则：

1. MuxLayer session 行的主键是第 8.1 节的四元组。不另造一个会在重扫时分叉的 id。内部可以有 rowid，对外永远带原生 id。
2. 一个原生 session 只有一个执行者。CodeLeveler 的执行者是已经在跑的 daemon。Claude/Codex 的执行者是 MuxLayer 自己拉起并记录了 pid 的进程。发现第二个 writer 时 attach 失败，不重试到把对方挤掉。
3. 多个 UI 可以订阅。写请求带 `client_request_id`。执行者忙时，CodeLeveler 走它自己的 steer/拒绝；Claude/Codex 在不支持 steer 时返回 `busy`，不排队成用户没看见的第二次执行。
4. 事件有 `(native_session_id, sequence)`。CodeLeveler 用 `last_sequence`。Claude/Codex 的受管进程由 Host 从 1 开始给自己发出的事件编号，并把原生 event id 放进扩展字段。重复的 `client_request_id` 返回第一次的结果。
5. 快照是某个 sequence 的投影。投影之后的事件才应用。CodeLeveler 的 `messages[].id` 在没有客户端 `message_id` 时不稳定，控制面以 sequence 和输入 id 为准，忽略再生的 UUID。
6. 读请求可以重试。写请求只有带着同一个 `client_request_id` 才可以重试。传输中断且没有这个 id 时，状态是 `outcome_unknown`，不自动再提交。这和 CodeLeveler `WireRequest` 的重试分级一致。
7. 审批 id 用原生 id。过期或已决议再提交，返回已决议，不发出第二次副作用。本轮没有测到真实过期时间，Phase 2 要先把 CodeLeveler 的审批 id 生命周期写成测试。
8. Host 崩溃：执行者如果是外部 CodeLeveler daemon，它还在，重连后 snapshot。执行者如果是 Host 的子进程，子进程应随 Host 的进程组退出；重启后会话是 `unknown` 或 `interrupted`，禁止标成 `completed`。这沿用现有 Agent Gateway 的对账原则。
9. 手机断线只影响订阅者。重连从最后的 sequence 补。补不齐就先 snapshot，再从该 sequence 续订。手机不是执行者，断线不取消 turn。
10. 能力在 `session.list` 的每一行里。UI 不显示该 Agent 没有的按钮。扩展字段放 `native` 对象，不塞进公共枚举。

结构化会话和 PTY 分开。PTY 只有字节流和退出码。审批、工具、完成必须来自协议事件。没有协议事件就保持未知。

## 10. 模块

仍在现有 Git 仓库里。不拆仓库。

| 模块 | 归属 | 部署 |
| --- | --- | --- |
| Agent Gateway（现有） | 留下，继续给 MCP 只读任务 | 本机进程 |
| Model Gateway（现有） | 留下 | 本机进程 |
| Session Discovery | 新增，Host 内 | 本机 |
| Session Registry | 新增表，MuxLayer SQLite | 本机 |
| Session Controller | 新增。CodeLeveler 走 Unix socket；Claude/Codex 走各自的受管进程 | 本机 |
| Event Synchronization | 新增，挂在 Controller 上 | 本机 |
| Device Authorization / Tunnel Client | Phase 5 才加 | 本机，向外连 Server |
| Desktop / CLI | 现有壳。Phase 1 加一个只读会话页或 `agentgate-serve sessions` | 本机 |
| Server：账号、Tunnel、Relay、反向代理、通知 | 新增独立二进制 | 可单独部署。不链接 CodeLeveler，不包含 Agent 执行 |
| App / Web | Phase 4 之后 | 独立客户端 |

Server 不执行 Agent，不保存模型 API Key，不持有仓库。Tunnel 只转发字节。Agent Remote 和 HTTP 反向代理是 Tunnel 上面的两个策略，不共用业务对象。

公网 Server 本轮只定边界，不写代码。

## 11. 分阶段计划

### Phase 1 · Session Discovery

范围：三个 Agent 的只读发现、统一索引、分页历史、本地 `session.list` / `session.read`、最小展示。不启动 Agent，不做 attach，不做手机，不做 Server。

契约：第 8 节。API 只读。

测试：每种 Agent 一份固定的小型历史夹具（结构照真实文件，内容是夹具，不是用户会话）。断言重启不产生第二行、坏行被计数、打不开的库变成 `unreadable`。另有一个手动 dogfood：对本机隔离 home 扫描，确认进程列表里没有新的 `leveler` / `claude` / `codex`。

完成：三个夹具都出现在 list 里，原生 id 稳定；`session.read` 能分出 user 与 assistant；不写原始文件。

风险：CodeLeveler 表结构会变。解析失败要显式，不能猜字段。Claude 2.1 的 jsonl 字段很多，只读取已核对的键。

### Phase 2 · CodeLeveler 原生接入

范围：Unix socket 客户端、create、subscribe、submit、snapshot、cancel、空闲 steer、重连。审批往返要有一条会真正触发 network 审批的测试，不能只靠模型听话。不改 Kernel。

契约：第 9 节里 CodeLeveler 已有的子集。`messages[].id` 不作为去重键。

测试：本轮这种双客户端探针收成自动化，使用隔离 `LEVELER_HOME`。断言一个 daemon、一行 task、两边文本一致、取消后 turn 为 interrupted。审批用例要断言 `approval_requested` 出现再 deny。

完成：隔离环境里双客户端看同一次真实模型输出，并且取消和审批各有一次真实事件。Desktop acceptance 不能替代这组测试。

风险：安装包和源码再次拉开时，先对一下 protocol minor。`AutoApprove` 不能从远程客户端打开。

### Phase 3 · Claude Code / Codex 受管会话

范围：Host 拉起的 `--print` / app-server。创建、恢复、流式、取消。Codex steer 必须带 `expectedTurnId`。审批只实现协议里真实会出现的请求。明确拒绝 attach 到已有 writer 或已有终端进程。

测试：隔离 `CODEX_HOME` 和临时 Claude 目录。第二个进程 resume 必须得到 active writer 错误或 Claude 的「这不是同一条事件流」。禁止用 mock server 代替这两个二进制。

完成：受管会话的标记字符串出现在流里；冲突路径返回结构化错误；不触碰用户 Desktop 的 app-server。

风险：PATH 上的 nvm Codex 是坏的。发现逻辑要校验 `--version` 真能跑，并允许同时识别 Desktop 自带的另一版本，而不是把 0.162 的 schema 套到 0.167 上。Claude CLI 和 npm SDK 0.1.77 不是同一个版本。

### Phase 4 · App / Web

范围：会话首页、历史、实时、新建、项目、审批、diff、按能力隐藏按钮。设备管理和公网访问不做。

测试：对 Phase 1–3 的本地 API 做端到端。没有运行证据的会话不显示「正在运行」。

完成：三个 Agent 的历史能打开；只有 CodeLeveler 和受管会话能看到实时按钮。

### Phase 5 · Server

范围：设备身份、绑定、通用隧道、Relay、Agent 字节转发、HTTP/WebSocket 反向代理、默认私有。Server 仓库目录可以仍在本仓库的独立 crate/二进制。

测试：隧道两端用固定字节流，不断言 Agent 语义。Agent 转发用例里 Server 的磁盘上不能出现仓库文件或 API Key。

完成：Server 在没有安装 CodeLeveler 和 Codex 的机器上能转发一条已认证的字节流，并拒绝未绑定设备。

### Phase 6 · 产品化

原生手机、推送、多电脑、审计、安装升级。依赖 Phase 5 的设备身份。没有 Phase 5 的证据不开始商店发布。

## 12. 证据位置

长期副本在 `docs/evidence/muxlayer-remote-phase0/`。只含实验标识和协议事件名。临时目录里的探针、模型输出和认证副本不入库。

| 项 | 位置 |
| --- | --- |
| MuxLayer HEAD | `2514d3efaa631c67320359d94edf2968ae30f4f3` |
| 长期证据 | `docs/evidence/muxlayer-remote-phase0/` |
| CodeLeveler HEAD / 安装包 | `c69967db` / `7185678f30de`，协议 crate 无差异 |
| CodeLeveler 探针 | `/tmp/muxlayer-phase0-cl/probe.py`，`/tmp/muxlayer-phase0-cl/evidence.json` |
| CodeLeveler session | `2dbd5a46-e99b-4f83-a7f7-4731622db904` |
| CodeLeveler runtime / pid | `3b1d0794-4f5a-49e3-a8d3-0c12e15d64ee` / `49454`（已停） |
| 取消的工具调用 | `call_00_xbo9nuqmp6ika5mfyuedrf0t` |
| Claude 新会话 | `1a626032-63be-4ab9-962b-b6d6dea05abd` |
| Claude 并发边界 | `8166388b-15ae-4616-9cb0-cf2088e8948d`，stdout 在 `/tmp/muxlayer-phase0-claude/` |
| Codex schema | `/tmp/muxlayer-phase0-codex-schema` |
| Codex 探针 | `/tmp/muxlayer-phase0-codex/evidence.json` |
| Codex thread / turns | `01a1dde2-1f35-7681-9b56-1ccac9838a74`；`01a1dde2-1f6b-7ee3-a0f8-9b63c5f9fa0c`；`01a1dde2-35d8-75b2-9314-658e9f42e9f7` |
| 用户历史只读样本 | CodeLeveler `34f7ce69-82ea-4a4f-bc0f-1d5e48ec2ef4`；Claude `3efe8c73-2191-4926-8dad-dda8c2605629`；Codex `01a1d9a9-0090-7b60-8284-4aad99915f3d` |

探针进程已停。隔离目录里的认证副本已删。用户原会话、原配置、Desktop 的 app-server 没有被这次实验连接。

## 13. 未验证、阻断、下一步

| 项 | 状态 | 处理 |
| --- | --- | --- |
| CodeLeveler 审批和澄清的真实往返 | NOT VERIFIED | Phase 2 用会触发 network 风险的确定性工具请求，不依赖模型自愿调用 |
| CodeLeveler 运行中 steer | NOT VERIFIED | 在 `tool_call_started` 之后、`tool_call_finished` 之前发 `SteerCurrentTurn` |
| 快照消息 UUID 每读一次都变 | SOURCE + LIVE | 控制面不用它做身份 |
| 一个 CodeLeveler 库打不开 | LIVE | 发现器标 `unreadable`。不在本轮修用户库 |
| Claude 审批、澄清、协议级中断 | NOT VERIFIED / 中断对 `--print` NOT SUPPORTED | 受管会话用杀进程；交互审批另做，不解析 TTY |
| Claude 第二个 resume 与第一个进程同时写同一 jsonl | LIVE 的风险 | Phase 3 禁止在 `agents --json` 仍列出该 id 时再 `--resume` |
| Codex steer 成功路径、审批、interrupt 的终态 | PARTIAL | 用 `expectedTurnId` 重测；准备一个必定产生命令审批的 turn |
| nvm Codex 二进制缺失 | LIVE | 发现时跑 `--version`，失败则试下一个候选 |
| Homebrew 0.162 与 Desktop 0.167 不是同一个服务器 | LIVE | 不把 schema 跨版本套用。不附着 Desktop 的 app-server，除非有独立的只读调查 |
| WebSocket 无 token 为 403，`unix://` 不是 JSON-RPC | LIVE | 多客户端不要假设 listen 地址等于会话总线 |
| CodeLeveler 全仓既有测试失败 | 未跑，按任务排除 | 不修 |
| 官方 Remote Control | DOCUMENTED ONLY，本轮未调用 | 不写入第三方能力表 |

没有需要改 Kernel 的阻断。CodeLeveler 缺的是 MuxLayer 侧的客户端，不是新的执行引擎。

## 14. Phase 1 的精确范围和验收

做：

- 在现有仓库增加只读发现和索引。数据目录用 MuxLayer 现有 SQLite，新表，不碰 `agent_sessions` 的语义。
- 三个扫描器：CodeLeveler `sessions.db`，Claude `~/.claude/projects`，Codex `~/.codex/sessions`。
- `session.list` 与 `session.read`。
- 一个本地只读入口，可以是 CLI 子命令或 Desktop 一页。只展示索引字段。
- 夹具测试和一次隔离目录 dogfood。

不做：

- 不调用 `submit`、`thread/start`、`claude -p`。
- 不写原始会话。
- 不把 `running` 设成真，除非该行同时带上本轮定义的运行证据。Phase 1 可以全部显示 `unknown`。
- 不接手机，不起 Server，不复用旧 Relay。
- 不把 Agent Gateway 的 `agent_run` 改成会话主机。

验收：

1. 三个夹具的原生 id 在重启后仍是一行。
2. `session.read` 在不存在 `leveler`、`claude`、`codex` 新进程的前提下返回至少一条 user 和一条 assistant。
3. 截断的 jsonl 和打不开的 sqlite 变成可见错误，list 里的其他会话还在。
4. 原始夹具文件的哈希在读取前后不变。

Phase 1 的准备状态是 READY。开始实现要另一次明确的实现任务。
