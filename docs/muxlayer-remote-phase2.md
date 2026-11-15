# MuxLayer Remote · Phase 2 实施报告

日期：2026-11-15  
实施基线：Phase 1 收口提交 `10e2a19`。产品版本 `2.0.12`。  
本轮只做 CodeLeveler 原生会话控制。没有 push，没有 tag，没有发版，没有进入 Phase 3。

## 结论

Phase 2 收口为 CLOSED。MuxLayer Desktop 能发现并接管同一个 CodeLeveler Runtime 上的原生会话，发送、运行中补充、取消、审批、澄清、新建和恢复都走原生协议。关掉桌面不会停掉正在执行的任务。重新打开后还是原来的会话。

| 判定 | 结果 | 证据 |
| --- | --- | --- |
| CODELEVELER PROTOCOL CLIENT | PASS | LIVE + AUTOMATED |
| RUNTIME DISCOVERY | PASS | LIVE |
| SESSION IDENTITY PRESERVATION | PASS | LIVE |
| LIVE SESSION ATTACH | PASS | LIVE |
| MULTI-CLIENT SYNCHRONIZATION | PASS | LIVE |
| SINGLE EXECUTION OWNERSHIP | PASS | LIVE |
| SESSION CREATE AND RESUME | PASS | LIVE |
| REAL MID-TURN STEER | PASS | LIVE |
| REAL CANCELLATION | PASS | LIVE |
| REAL APPROVAL ROUNDTRIP | PASS | LIVE |
| REAL CLARIFICATION ROUNDTRIP | PASS | LIVE |
| SNAPSHOT AND EVENT CONSISTENCY | PASS | LIVE + AUTOMATED |
| DISCONNECT AND RECOVERY | PASS | LIVE |
| DESKTOP REAL ACCEPTANCE | PASS | LIVE |
| PHASE 1 REGRESSION | PASS | AUTOMATED |
| EXISTING GATEWAY REGRESSION | PASS | AUTOMATED |
| REAL DOGFOOD | PASS | LIVE |
| PHASE 2 | CLOSED | |
| PHASE 3 IMPLEMENTATION READINESS | READY | |

证据在 `docs/evidence/muxlayer-remote-phase2/`。没有真实执行证据的项没有写成 PASS。

## 1. 实施基线

Phase 1 已经 CLOSED。Session Host 在 Desktop 进程里，只做发现和只读历史。本轮没有重做 Phase 0 审计，只核对了和原生控制有关的部分。

| 项 | 值 |
| --- | --- |
| MuxLayer HEAD | `10e2a19` |
| 安装的 leveler | `/opt/homebrew/bin/leveler` 1.0.27（`a449be76bd7d`） |
| CodeLeveler 源码 | `644d765c`，本轮没有修改 |
| Client Protocol | major 1 / minor 18 |
| 帧 | 大端 u32 长度 + JSON 信封，上限 64 MiB |
| 并行分支 | `codex/provider-catalog` 没有并进 |

执行宿主自己的协议 major 2 不是这条 Unix socket 的客户端协议。客户端不发 TCP Handshake。`client_kind` 固定为 `local_interactive`。没有把 `ClientKind::Remote` 当成认证，也没有打开 AutoApprove 或 FullAccess。

## 2. 原生 Runtime Client

MuxLayer 不依赖 CodeLeveler 仓库。按当前 wire schema 写了最小客户端，放在现有 Session Host 里。

| 模块 | 作用 |
| --- | --- |
| `leveler_wire.rs` | 长度前缀帧、版本、未知字段、错误标志 |
| `leveler_client.rs` | 短请求、订阅、超时、断连 |
| `leveler_discover.rs` | socket 候选和协议探测 |
| `leveler_projection.rs` | Snapshot 与事件投影 |
| `leveler_control.rs` | 发现、接管、命令、订阅恢复 |

握手要求 major 相同。minor 不同仍接受，未知字段留在 JSON 里。major 2 拒绝。超时和 `outcome_unknown` 是结构化错误，客户端不会把它们当成成功后再发一次。

订阅不重放。事件缺口把连接标成可能过期，再拉权威 Snapshot。断线不会被写成 completed。

## 3. Runtime Discovery

发现沿用 Phase 1 的 `LEVELER_HOME` 和项目 slug。socket 名是规范路径 SHA-256 的前 16 位十六进制。`/tmp` 在本机上规范成 `/private/tmp`。no-workspace 使用固定哈希。

socket 文件存在不算在线。必须 `runtime_info` 读到健康信息才标在线。连不上的自定义 socket 保持失败，不假装发现成功。自定义 socket 从 Session Host 的配置写入，不另建索引。

已有 Runtime 在应答时，MuxLayer 不启动第二份。只有 socket 没有应答时，才按官方方式拉起：`LEVELER_BIN` 或 `leveler`，`--repo <dir> serve` 或 `serve --no-workspace`，`--ready-json`，`process_group(0)`。不传 `--config-dir`，不传 `--auto-approve`。进程由系统接管，MuxLayer 退出时不杀它。

隔离环境里，Desktop 新建会话没有拉起第二个 serve。后来 Runtime 被 TUI 重新拉起，父进程是 TUI，不是 Desktop。

## 4. Session Controller

命令加在现有 `session.list` / `session.read` 旁边，没有改这两个名字。

| 操作 | Tauri 命令 | 原生动作 |
| --- | --- | --- |
| 探测 | `session_leveler_probe` | `runtime_info` |
| 视图 | `session_leveler_view` | 每秒对一次 Snapshot 头 |
| 接管 | `session_leveler_attach` | 校验会话 ID、Snapshot、订阅 |
| 新建 | `session_leveler_create` | `create_session_identified`，有指令再 `submit_message` |
| 打开 | `session_leveler_open` | `open_session`，不启动模型 |
| 继续任务 | `session_leveler_resume` | `resume_task` |
| 发送 | `session_leveler_send` | 空闲时提交，运行中改为 Steer |
| 停止 | `session_leveler_interrupt` | 原生取消 |
| 审批 | `session_leveler_approval` | 转发原生决定 |
| 澄清 | `session_leveler_clarification` | 转发原生回答 |
| 自定义 socket | `session_leveler_add_socket` | 只记录接入点 |

新建使用 `assisted` + `interactive`，协作模式显式传 `chat` / `plan` / `goal`。桌面默认是对话。创建本身不自动再开一轮之外的隐藏执行。

Claude Code 和 Codex 的控制命令直接拒绝。列表上也不给它们控制按钮。

## 5. 稳定会话身份

历史主键仍是 Phase 1 的 device、agent、native session id 和 namespace。`runtime_id` 和 pid 只描述当前进程。

接管已有会话不新建行。Runtime 重启后 `runtime_id` 不变、pid 变了，历史会话还是原来的两条。Desktop 新建的第二条会话 id 是 `95838098-4102-4494-8922-8de94df1e492`，没有覆盖 TUI 创建的 `af34eebd-a752-4d90-8b94-a2aaae30737c`。

不同项目的 socket 哈希不同。探测测试覆盖了项目之间不串、no-workspace 用固定哈希。

## 6. Snapshot 与事件

Snapshot 重建它覆盖的行，不把整份历史再追加一遍。去重不用会变的 Snapshot UUID，也不用文本是否相同。

| 行 | 键 |
| --- | --- |
| 已投递、待处理、已取消的输入 | 原生 input id |
| 带 ordinal 的转录行 | `ordinal:{n}` |
| 两者都没有 | 只在这一份快照内的 `snap:{index}` |
| 工具 | 原生 tool id |

CodeLeveler 的 `ui_message_at` 对没有 input id 的历史行每次生成新 UUID。这是源码事实，运行中也看到同一句用户话的 id 在变。MuxLayer 不靠 UUID 判断新增，所以窗口里没有把同一句显示成两行。本轮没有改 CodeLeveler Kernel，也没有用消息哈希掩盖这件事。

事件流可能丢掉终态。`tool_call_started` 会把「运行中」留下。详情每秒用 Snapshot 头对账：有活动工具或执行任务才算运行中，空闲快照清掉这个标志，失败时保留缓存，不断成完成。对账不替换已经投影的消息。

`last_sequence` 属于当前进程。pid 或 `runtime_id` 变化时丢掉内存游标，再用新 Snapshot 的序号。不把旧进程的序号套到新实例上。

## 7. 多客户端与执行所有权

Turn 准入、工具执行、取消和审批都在 CodeLeveler Runtime。TUI 和 MuxLayer 都是客户端。

发送带 `command_id`。相同 `command_id` 由原生回执挡住。连接在确认前断开，返回 `LEVELER_OUTCOME_UNKNOWN`，桌面保留同一个 request id，不自动再提交。超时也走这条路径。

同一会话不能同时开两个主 Turn。运行中的普通发送是 `steer_current_turn`。空闲时才是 `submit_message`。版本冲突映射为冲突，不静默重试，也不覆盖原生状态。

审批选项跟原生标志走：需要人工同意时只有一次允许和拒绝；项目级、始终允许只在原生说可以持久化时出现。MuxLayer 不自己放行工具。

## 8. 真实控制结果

隔离目录：`LEVELER_HOME=/tmp/muxlayer-phase2-home`，仓库 `/private/tmp/muxlayer-phase2-work`。没有动用户正在用的会话，也没有停生产 MuxLayer（74991）和 Agent Gateway（75025）。

验收结束时这个库里有 2 个会话、16 个 turn。标记和终态如下。

| 场景 | 结果 |
| --- | --- |
| A 接管 | TUI 创建 `af34eebd-…`。桌面列表 Runtime 在线，接管后会话 ID 一致，助手原文是 `PHASE2MARK-A-7f3c`，状态已同步。没有第二个 serve |
| B 桌面发送 | 第 2 轮完成，助手原文是 `PHASE2MARK-B-9k2m`。TUI 记录里有同一标记 |
| C 运行中 Steer | 第 4 轮仍在跑 `sleep` 时发送补充。同一 turn 先出现 `PHASE2MARK-TOOL3`，再出现 `PHASE2MARK-STEER`，然后 completed。没有第二个主 Turn |
| D 取消 | 第 7 轮 `interrupted`。工具事件含 cancelled。stdout 没有打出标记 |
| E 审批 | 三次 `approval_resolved`：拒绝 `a87d62a2`（文件还在）、`approve_once` `814058ab`（文件被删）、两个客户端同时拒绝 `22193521`（一次 ack，一次 already resolved，文件还在） |
| F 澄清 | `clarification_requested` `8ace82cc`，桌面提交 blue。持久类型是 `clarification_answered`。再次回答被拒绝。助手和 TUI 都写了 blue |
| G 新建 | 桌面创建 `95838098-…`，助手原文是 `PHASE2MARK-G-c3n8`。短 TUI 的标题是该任务已完成。原会话还在 |
| G 恢复 | 对 `af34eebd-…` 点继续任务，第 13 轮完成，回复仍提到 `PHASE2MARK-ASK-4c8e`。会话数仍是 2 |
| H 断线 | 第 15 轮 status=running 时 SIGTERM 掉验收桌面。44 秒后该轮 completed，标记 `PHASE2MARK-HOLD2`。serve 37991 和 TUI 92375 还在。重新打开桌面后仍是 2 个会话、16 个 turn，没有再提交 |

第 14 轮是同一次断线验收里提前跑完的 sleep，当时桌面还在，不拿它当断线证据。第 5、6、8、9、10 轮是更早的取消和审批尝试留下的 completed turn，取消证据只认第 7 轮的 interrupted。

Runtime 重启发生在当时没有活动 turn 的时候。SIGTERM 旧 serve 24509 后，TUI 拉起 37991。`runtime_id` 仍是 `9a2ac26f-32e7-424a-bf33-27b8e2379967`。Snapshot 序号停在当时的 395，turn 数没有增加。运行中杀掉 Runtime 本身没有做。

审批没有使用 AutoApprove 或 FullAccess。`curl` 在 assisted 下不会询问；工作目录外的绝对路径 `rm` 会询问。拒绝和竞争用的文件还在，允许用的文件已被原生工具删除。

## 9. 新建、恢复和桌面

查看历史不会启动模型。打开 Runtime 走 `open_session`。继续任务才走 `resume_task`。空闲时按钮是发送，运行中是补充当前任务和停止。

列表状态来自探测或已接管的投影，不从正文猜。未接管但 Runtime 有应答是「Runtime 在线」。接管后空闲是「Runtime 空闲」，执行中是「进程运行中」。旧包把空闲误显示成「当前运行态未知」，新包的窗口截图里已经是「Runtime 空闲」。

新建会话在历史索引写上之前，`session.read` 会返回 NOT_FOUND。这个错误不再铺到列表上。单测锁住了这件事。当时的窗口上出现过这条红字，修过之后重新打开的窗口上没有。索引已经存在的会话不会再触发这条竞态，所以竞态本身没有在新窗口里再点一次新建。

`继续任务` 在「当前没有运行中的 turn，且 Snapshot 带了 task 终态或 interrupted」时出现。CodeLeveler 对 Completed+Answered 和 Interrupted 允许恢复，对 Cancelled 不允许。这里的判断比 Cancelled 更宽：只要终态字符串非空就会显示按钮。验收里点到的是 completed 之后的恢复，没有误恢复一个 Cancelled turn。

工具详情默认折叠。Plan 只显示摘要。Claude Code 和 Codex 仍是 Phase 1 只读。

窗口验收用的是带 `tauri/custom-protocol` 的 debug 包，临时 identifier 是 `com.mengmian.agentgate.phase2accept`，源码里的 identifier 已改回 `com.mengmian.agentgate`。数据目录是独立的 phase2accept 库。截图 `desktop/reattach.png` 是关掉桌面再打开后的会话页。

## 10. Host 生命周期

Session Host 仍在 Desktop 进程里。关窗口只是隐藏。进程退出时 `leveler_shared().shutdown()` 只停本客户端的订阅。单测确认取消计数是 0。

第 15 轮正在运行时杀掉验收桌面，原生 sleep 继续并完成。重新打开后接管的是同一个 id。Desktop 不是 serve 的父进程。

这足够完成本轮。没有为以后的手机端另做 Daemon、公网 Server 或 Tunnel。

## 11. 自动化测试

`cargo test --lib`：1877 passed，0 failed，3 ignored。其中 CodeLeveler 客户端、发现、投影和控制器 41 个都通过。覆盖握手、帧、超时、未知字段、不兼容 major、Snapshot、订阅、断连、身份不串、接管不新建、运行中 steer、序号前进、空闲快照清掉运行标志、outcome unknown 不重发、审批不跨会话、澄清只转发一次、关闭不取消、两个客户端看同一次执行、Claude/Codex 拒绝、应答中的 socket 不再启动。

`src/pages/Sessions.test.tsx`：11 passed。只读会话没有控制按钮。尚未进索引的实时会话不会变成整页错误。

Phase 1 的发现、去重、增量、来源错误和只读历史，以及 Model Gateway、Agent Gateway、MCP、`session_sync` 都在同一次 `cargo test --lib` 里。这是 AUTOMATED，不是又一轮真实窗口回归。

## 12. 回归与剩余问题

CodeLeveler 仓库没有改动。MuxLayer 索引的 `user_version` 仍是 12。没有第二套会话索引，没有把控制塞进 `agent_run`，没有复活旧的 relay。

剩余问题不阻止 Phase 2 收口，也不阻止以后单独做 Phase 3 的准备：

| 项 | 说明 |
| --- | --- |
| Snapshot UUID | CodeLeveler 对部分历史行每次生成新 id。MuxLayer 已绕开。要根治得改 Client Protocol / Presentation，本轮没有改 Kernel |
| 恢复按钮 | 比原生的 Cancelled 不可恢复更宽。验收没有踩到误恢复 |
| Runtime 重启 | 重启对账是在没有活动 turn 时做的。活动 turn 期间只验证了关掉 MuxLayer，没有在工具运行中杀掉 Runtime |
| 远程 | 本轮没有公网入口。Unix socket 的 0600 只是本机同用户边界 |

Phase 3 的实施准备是 READY。本轮停在这里，不开始 Claude Code、Codex、手机端或公网连接。
