# MuxLayer Remote · Phase 1 实施报告

日期：2026-11-15  
实施基线：Phase 0 文档提交 `10a1045`（`docs/muxlayer-remote-phase0.md`）。审计时的产品版本仍是 `main` `2514d3e`，v2.0.12。并行分支 `codex/provider-catalog`（`507dfda`）没有并进。  
本轮只做只读历史发现。没有 push，没有 tag，没有发版，没有进入 Phase 2。

## 结论

Phase 1 收口为 CLOSED。真实 MuxLayer Desktop 窗口里点过「会话」，三个 Agent 的本机历史、筛选、分页和来源错误都按原生身份核对过。只读契约按打开方式和内容哈希核对过。Phase 2 的实现准备是 READY，实施状态是 NOT STARTED。本轮没有进入 Phase 2。

| 判定 | 结果 |
| --- | --- |
| SESSION HOST ARCHITECTURE | PASS |
| THREE-AGENT HISTORY DISCOVERY | PASS |
| SESSION IDENTITY AND DEDUP | PASS |
| INCREMENTAL DISCOVERY | PASS |
| HISTORY PAGINATION | PASS |
| SOURCE ERROR RECOVERY | PASS |
| DESKTOP SESSION WORKSPACE | PASS |
| READ-ONLY GUARANTEE | PASS |
| EXISTING GATEWAY REGRESSION | PASS |
| REAL DOGFOOD | PASS |
| PHASE 1 | CLOSED |
| PHASE 2 TECHNICAL FEASIBILITY | FEASIBLE |
| PHASE 2 IMPLEMENTATION READINESS | READY |
| PHASE 2 IMPLEMENTATION STATUS | NOT STARTED |

收口证据在第 14 节和 `docs/evidence/muxlayer-remote-phase1/closure.json`。

同一天、提交 `86c7241` 时的判定是 PARTIAL。当时库测试和本机扫描已经通过，Tauri 窗口没有点过，Phase 2 被写成 BLOCKED。那份判定保留在下面，窗口验收和 readiness 修正在第 14 节。

| 判定（86c7241） | 结果 |
| --- | --- |
| SESSION HOST ARCHITECTURE | PASS |
| CODELEVELER HISTORY DISCOVERY | PASS |
| CLAUDE CODE HISTORY DISCOVERY | PASS |
| CODEX HISTORY DISCOVERY | PASS |
| SESSION IDENTITY AND DEDUP | PASS |
| INCREMENTAL DISCOVERY | PASS |
| HISTORY PAGINATION | PASS |
| SOURCE ERROR RECOVERY | PASS |
| DESKTOP SESSION WORKSPACE | PARTIAL |
| READ-ONLY GUARANTEE | PASS |
| EXISTING GATEWAY REGRESSION | PASS |
| REAL DOGFOOD | PARTIAL |
| PHASE 1 | PARTIAL |
| PHASE 2 READINESS | BLOCKED |

## 1. Phase 0 与实施基线

Phase 0 已经确认：Model Gateway 做模型代理，Agent Gateway 是独立的只读任务服务，`session_sync` 只统计用量。三套会话身份互不相通。Agent Gateway 的 `agent_run` 会自己拉起执行实例，不能接管用户已经打开的交互会话。

本轮没有重做那次审计。HEAD 从 `2514d3e` 只前进了 Phase 0 文档提交 `10a1045`，Gateway 代码没有变。Phase 0 的长期证据仍在 `docs/evidence/muxlayer-remote-phase0/`。

## 2. Session Host 实际架构

新平面在 Desktop 进程里，不是新的常驻 Daemon，也没有塞进 `agent_run`。

| 模块 | 位置 | 做什么 |
| --- | --- | --- |
| Discovery | `session_host/{codeleveler,claude,codex}.rs` | 只读扫描三个原生目录 |
| Registry | `session_host/registry.rs` | 一条会话一个事务，写入派生索引 |
| History Reader | `session_host/query.rs` | 分页时再读原生历史 |
| Query API | `app/commands/sessions.rs` | Tauri 命令，`spawn_blocking` |
| 后台扫描 | `session_host/periodic.rs` | 启动约 3 秒后扫一次，之后每 30 秒 |

`src-tauri/src/lib.rs` 在 `session_sync` 之后调用 `session_host::spawn`。扫描失败只打日志，不让 Model Gateway 或 Agent Gateway 启动失败。没有新的 CLI 子命令，没有公网监听。

索引是派生数据。正文留在原生 SQLite 或 JSONL 里。JSONL 只在 MuxLayer 库里存偏移。CodeLeveler 的历史每次用 SQL `LIMIT` 现读，不把 payload 复制进 MuxLayer。

## 3. 模块和数据库变更

新增 `src-tauri/src/session_host/`。Desktop 命令是 `session_list`、`session_read`、`session_refresh`、`session_scan_status`、`session_projects`。前端类型由 specta 生成，在 `src/lib/bindings.ts`。

表加在 `ensure_additive_tables`，`CREATE TABLE IF NOT EXISTS`。`CURRENT_SCHEMA_VERSION` 仍是 12，不提高 `user_version`，避免旧版 2.0.5 拒绝打开。

| 表 | 内容 |
| --- | --- |
| `session_host_device` | 一行本机 `device_id` |
| `session_host_sessions` | 身份、标题、项目、时间、摘要、locator、读取状态、能力 |
| `session_host_messages` | JSONL 的序号、角色、偏移。没有正文 |
| `session_host_conflicts` | 同一身份、两个都还在、inode 不同 |
| `session_host_sources` | 每个来源的可用性、最近错误 |
| `session_host_scan` | 单行扫描状态 |

`agent_sessions`、`agent_tasks`、模型缓存、用量日志的语义没有改。`migration_keeps_gateway_rows_and_schema_version` 锁住了这一点。

`device_id` 同时写在表里和数据目录旁的 `session-host-device-id`（Unix 上 `0600`）。文件优先。空数据目录不写文件。

## 4. 原生会话身份契约

身份是 `device_id + agent + native_session_id + namespace`。Source Locator 是路径、inode、大小、mtime、字节偏移和原生存储版本，不是身份。

| Agent | `native_session_id` | `namespace` |
| --- | --- | --- |
| `codeleveler` | `sessions.id` | 规范化的 `LEVELER_HOME` 加项目 slug |
| `claude-code` | JSONL 里第一个 `sessionId`；没有则用文件名 | 规范化的配置目录加项目目录名 |
| `codex` | 第一个 `session_meta.id` | 只使用规范化的 `CODEX_HOME` |

Codex 的 namespace 不加 rollout 相对路径。Phase 0 草稿里写过相对路径。加上之后，文件归档会被当成另一个会话。本轮把路径留在 locator 里，确认是同一 thread id 就更新 locator。

同一原生 id、两条路径都还在、inode 不同：不覆盖 locator，写入 `session_host_conflicts`，`conflict=1`。旧路径已经不在：视为移动，更新 locator。同一 inode 的硬链接不是冲突。不同 namespace 是两行。后来的成功 upsert 不会把 `conflict` 清掉。

同一路径上的 JSONL 被换成另一个原生 id：旧行标成 `missing`，错误是 `source file now contains a different session`，再索引新 id。替换文件比旧偏移更长时，先读文件头（最多 16 行或 1MiB），不能把新会话当成旧会话的追加。

消息身份：

- CodeLeveler：`m:{row id}`，顺序用 `ordinal`。不用会变的 snapshot UUID。一行一条展示消息。
- Claude Code：行上的 `uuid`，没有则用字节偏移。
- Codex：payload 的 `id`。`function_call` 和 `function_call_output` 不共用 `call_id`。没有 id 时用 `ord:{byte offset}`。不按文本去重。

## 5. 三个 Agent 的实际读取能力

环境变量 `LEVELER_HOME`、`CLAUDE_CONFIG_DIR`、`CODEX_HOME` 优先于默认家目录。一个 Agent 的目录不存在记为 `absent`，不挡住另外两个。

### CodeLeveler

扫描 `state/projects/*/sessions.db` 和 `state/no-workspace/sessions.db`。工作目录来自旁边的 `.repository-root`，否则用 `sessions.repository`，再没有就是 `unknown`。标题用第一条非空 goal，否则摘要，再没有就是 `unknown`。

打开方式是 file URI `mode=ro`，加上 `SQLITE_OPEN_READ_ONLY`、`PRAGMA query_only=ON`、`busy_timeout` 1500 毫秒，然后探测 `sqlite_master`。文件头标明 WAL 且旁边没有 `-wal` 时，在调用 `sqlite3_open` 之前直接记为 `unreadable`。原因：本机捆绑的 SQLite 3.46 即使用只读标志，也会为了打开这种库而新建空的 `-wal` 和 `-shm`。那是在改用户目录。不用 `immutable=1`。不 checkpoint，不改 schema，不修库，不启动 `leveler serve`。

`user` 且 origin 为 `protocol_repair`、`runtime_notice`、`background_task_results`、`compaction_summary` 的记录归为 system。`tool_result` 归为 tool。每次扫描都重读元数据，不只看 `updated_at`。

本机两个没有 `-wal` 的库按设计保持 unreadable：`dogfood-8cad9d7ffee3e98e`、`devorder-87163aab4fea4f77`。它们不是空库。其余可读库给出 93 个会话。

### Claude Code

只读 `~/.claude/projects/<项目>/*.jsonl` 的顶层文件，不进入 `subagents/`。跳过 `attachment`、`file-history-snapshot`、`api-request` 及其 blob/shape、`atis-latch`、`last-prompt`、`mode`、`permission-mode`、`queue-operation`、`progress`、`summary`。`ai-title` 只贡献标题。`isMeta` 是 system。`isSidechain` 是辅助记录，不单独开会话。同一文件里后来的另一个 `sessionId` 不注册成第二个会话，计数留在原生 JSON 里。用户的 `tool_result` 是 tool。同一条 assistant 里既有文本又有 `tool_use` 时，角色仍是 assistant，并带上 `tool_name`。

未知字段不让整文件失败。完整的坏 JSON 行记入坏行，其余消息保留。错误文本不带行内容。不运行 `claude -p` 或 `--resume`。

### Codex

从 `CODEX_HOME/sessions` 向下最多 6 层，只收 `rollout-*.jsonl`。第一个 `session_meta.id` 是这个文件的会话。后面另一个 id 视为嵌入的父会话，不另注册。子代理自己的 rollout 文件仍是独立会话。

有 `response_item` 时，`event_msg` 的 `item_completed` 不进入展示。`event_msg` 只提供生命周期：`task_complete` 是 completed，`turn_aborted` 是 interrupted，`task_started` 不是 running。一个文件完全没有对话型 `response_item` 时，才回退到 `item_completed`。一旦出现 `response_item`，从偏移 0 重建，不把两套记录叠在一起。`developer` 归为 system。只有加密内容的 reasoning 丢掉。不启动 app-server，不调用 `thread/resume` 或 `thread/start`。

## 6. 增量发现与异常恢复

启动扫描、手动刷新、约 30 秒一次的后台扫描共用一把进程锁。锁被占用时返回正在扫描，不写第二份。上次状态若停在 `running`，先记成 `interrupted` 再扫。

JSONL：指纹是 `inode:size:mtime`。指纹、路径都没变且没有握住的半行时，跳过文件。mtime 只用于这个跳过，不表示进程在跑。从已保存偏移继续，仅当路径和 inode 相同且文件不比偏移短。截断、换 inode、变短都从 0 重建。半行先握住，下次再试。只有指纹未变、半行已经握住、而且这段已经是合法 JSON 时，才接受没有换行的尾行。非法半行继续握住，不计成坏行。坏行保留其余历史。

来源暂时打不开：保留已有索引，标上状态和错误，不删历史，不伪装成空会话。文件真的不在了才标 `missing`。SQLite 里某一行会话被删、库文件还在，则标那一行 missing。一个打不开的 CodeLeveler 库不中断同一次扫描里的其他库。来源恢复后下一次扫描会重新读。

`completed_with_errors` 只在存在非 `absent` 的来源错误时使用。

## 7. session.list / session.read

传输是现有 Tauri 命令，snake_case。没有 HTTP。

`session.list`：默认 50 条，最多 100。可按 agent、项目、标题或摘要筛选。搜索最长 200 字符，`%`、`_`、`\` 会转义。排序是 `updated_at` 降序，然后 agent、原生 id、namespace 升序。游标是这四元组。多取一条用来给出 `next_cursor`。响应带扫描状态和来源错误摘要。

`session.read`：客户端给 agent、原生 id、namespace。`device_id` 由服务端填入；对不上则是 not found。不接受客户端传来的文件路径。默认 30 条，最多 50。从较新的一侧往回翻，页内按时间正序。文本 8000 字，工具详情 2000 字，标题 120，摘要 160，错误 300。大文件按偏移读对应区间，不把整个文件读进内存。

角色是 `user`、`assistant`、`tool`、`system`、`unknown`。读失败把 `read_status` 设成显式状态，不返回假的空成功。

能力在读出时按代码重算，不信库里被改过的 JSON。三个已知 Agent：`discover` 和 `read_history` 为真，`native_resume_supported` 为真，`muxlayer_resume`、`attach`、`submit`、`steer`、`interrupt`、`approval` 全为假。`runtime_status` 固定 `unknown`，`runtime_verified` 固定 false。原生历史里的 `running` 只是记录，不是当前进程。

没有 create、resume、submit、steer、interrupt、approval。

## 8. Desktop

路由 `/sessions`，侧栏工具组第一项，文案「会话」/ Sessions。三个 Agent 共用一个列表：全部、分 Agent、按项目、搜索、加载更多、手动刷新。详情按需调用 `session.read`，工具调用放在默认收起的 `details` 里，可以加载更早的历史。原生状态 `running` 只显示为历史记录。`data-testid=live-running` 只在 `runtime_verified && runtime_status==running` 时出现，Phase 1 不会出现。没有发送、恢复、审批、中断按钮。Agent 未安装是一句安静说明。只有不可读错误、列表为空时，显示错误而不是「还没有会话」。

交互证据是 Vitest，不是窗口截图：

```
vitest run src/pages/Sessions.test.tsx src/components/layout/AppShell.test.tsx src/lib/i18n.test.tsx
Test Files  3 passed (3)
Tests       18 passed (18)
```

覆盖了同一列表里的三个 Agent、筛选、折叠的工具、加载更早、记录中的 running 不显示为实时、不可读空态、刷新。`localStorage` 有一条既有的 `--localstorage-file` 警告，测试仍通过。

没有浏览器工具能进 Tauri webview。写到 `86c7241` 时没有启动 Desktop 窗口，没有点击「会话」页，也没有截图。因此当时 DESKTOP SESSION WORKSPACE 是 PARTIAL。真实窗口验收在第 14 节。

## 9. 自动化测试及回归

`cd src-tauri && cargo test --lib session_host -- --test-threads=8`：收口时 15 passed。未设置 `MUXLAYER_SESSION_DOGFOOD` 时，真实家目录测试直接返回。

| 测试 | 锁住的行为 |
| --- | --- |
| `reads_three_agent_histories_without_changing_bytes` | 三种真实结构夹具、角色、读取前后字节一致 |
| `identity_survives_rescan_restart_move_and_conflict` | 重扫、重启、移动、冲突、不同 namespace |
| `incremental_jsonl_and_sqlite_updates_are_visible` | 半行、追加、坏行、截断、SQLite 更新、已有 WAL 里的新消息 |
| `source_errors_do_not_hide_other_sessions` | 一个坏库不挡住兄弟库 |
| `list_and_read_are_bounded_and_stable` | 分页、筛选、设备不匹配、篡改的运行态被忽略、8000 字截断 |
| `codex_subagent_file_keeps_its_own_id_and_response_items_replace_events` | 子代理文件用自己的 id；`response_item` 替换 `event_msg` |
| `migration_keeps_gateway_rows_and_schema_version` | 旧网关行还在，`user_version` 仍是 12 |
| `session_host_sources_do_not_spawn_or_listen` | 生产源码没有 `std::process`、`Command::new`、`TcpListener`、`immutable=1` |
| `a_busy_scan_does_not_start_a_second_one` | 扫描锁 |
| `empty_home_is_not_an_error_and_large_text_is_truncated` | 空目录不是错误 |
| `permission_denied_is_explicit` | `chmod 000` 是 `permission_denied`；`chmod 644` 且 mtime 不变时重新读入 |
| `codex_permission_restore_rereads_without_mtime_change` | Codex 权限恢复后从头重读，不从缺少 `session_meta` 的尾部接着读 |
| `readonly_scan_does_not_create_wal_sidecars` | 缺 `-wal` 的库不打开，也不新建 sidecar |
| `replacing_a_longer_jsonl_does_not_keep_the_old_id` | 更长的替换文件不会沿用旧 id |
| `dogfood_real_homes_redacted` | 见第 10 节 |

全库回归：`cargo test --lib -- --test-threads=8`。`86c7241` 时是 `1835 passed; 0 failed; 3 ignored`，15.88 秒。收口时补了一条恢复测试，结果是 `1836 passed; 0 failed; 3 ignored`，14.99 秒。被忽略的三个仍是 `live_read_only_commands_are_denied`、`native_owner_helper`、`owner_helper`。没有删除或放宽断言。

## 10. 本机真实会话

命令与数字在 `docs/evidence/muxlayer-remote-phase1/dogfood.json`。家目录环境变量未设置，扫的是 `~/.leveler`、`~/.claude/projects`、`~/.codex`。

一次扫描 112.2 秒：`completed_with_errors`，343 个会话，2 个来源错误。Claude Code 241，CodeLeveler 93，Codex 9。CodeLeveler 9 个库可读，2 个 unreadable。重启索引后再扫，`sessions_seen` 仍是 343。

抽样只打印身份前 8 位和角色计数。三边都读到了 `user` 和 `assistant`，`runtime_status=unknown`，`runtime_verified=false`。Codex 消息最多的那个会话，最近 200 条几乎全是工具调用；断言改为在索引里找「同一页 50 条里同时有 user 和 assistant」的窗口，再用 `session.read` 读那个窗口。索引角色计数：Codex user 47、assistant 269；Claude Code user 1921、assistant 172281。CodeLeveler 的正文不进索引，角色来自现读。

隔离目录上的追加、半行、坏行、截断、移动和 SQLite 更新由第 9 节的夹具测试覆盖，夹具结构按真实文件，内容不是用户会话。本轮没有往用户正在用的会话里追加记录。

写到 `86c7241` 时 REAL DOGFOOD 是 PARTIAL：本机发现、筛选所需的数据和历史角色已经读到；Desktop 窗口没有打开。窗口里的逐条打开记录在第 14 节。

## 11. 未启动 Agent、未改原生数据

扫描前后用 `ps` 比较命令行里含 leveler / claude / codex、且不是 cargo、agentgate、muxlayer 的 pid。`new_agent_pids=0`。用户本来就在跑的进程不记成 Phase 1 启动的进程。生产源码没有进程启动和监听。

文件清单比较了 CodeLeveler 的 `sessions.db`、`-wal`、`-shm`，Claude 项目目录顶层 JSONL，以及 Codex 的 `rollout-*.jsonl`。

| 项 | 结果 |
| --- | --- |
| 新增文件 | 0 |
| 消失文件 | 0 |
| 数据库或 `-wal` 字节变化 | 0 |
| `-shm` | 9 个，inode 和 32768 字节大小不变，mtime 变了。读已有 WAL 时会发生 |
| 缺 `-wal` 的两个库 | 仍然没有 sidecar，文件本身未变 |

有一个 Claude JSONL（前缀 `151ec7ba`）在窗口内从 2405927 字节长到 2442347，inode 相同，增加 36420 字节。这是追加，不是换文件。Session Host 对原生 JSONL 没有写路径。同一项目上原本就有 Claude 在写。不能把这次增长算成扫描器改写了历史，也不能把这个文件说成字节级未变。

更早一次 dogfood 曾经踩中 SQLite 3.46 的副作用：对没有 `-wal` 的库调用只读 open，会新建空 `-wal` 和 32768 字节的 `-shm`。那四个文件已经从用户目录移走并删除，没有放回去，也没有修库。当前代码在打开前拒绝这种库。本轮清单证明 sidecar 没有再生。

没有模型请求。扫描不走 Model Gateway。

## 12. 未完成事项和实际风险

| 项 | 状态 |
| --- | --- |
| Tauri 窗口里的会话页 | 收口时已在真实窗口点过，见第 14 节 |
| 两个 CodeLeveler 库 | 保持 unreadable。不修 |
| 读已有 WAL 时 `-shm` 的 mtime | 会变。不写数据库页 |
| 扫描与用户自己的 Agent 同时写同一 JSONL | 扫描只读。文件仍可能被那个 Agent 追加 |
| Codex namespace | 只用 `CODEX_HOME`，与 Phase 0 草稿不同，是为了移动文件不产生第二行 |
| 原生 schema 再变 | 缺必需列时返回 `unsupported_schema`，不猜 |
| nvm 上的 Codex 二进制 | 本轮不执行 Codex。版本差是 Phase 3 的风险 |
| 后台 30 秒扫描 | 只读，但会重复打开用户库。大目录一次约 110 秒量级，锁住时下一轮跳过 |

## 13. Phase 2 还缺什么

Phase 1 现在能交给后续阶段的是：稳定身份、locator、只读历史分页，以及全部为假的 `muxlayer_*` 能力位。运行态没有证据，接口会继续返回 unknown。

Phase 2 在 Phase 0 里是 CodeLeveler Unix socket 客户端：create、subscribe、submit、snapshot、cancel、空闲 steer、重连。这些函数本轮不存在。审批往返和运行中 steer 在 Phase 0 仍是 NOT VERIFIED。快照消息 UUID 不能当消息身份，本轮历史 id 已经避开它。

Claude Code 和 Codex 不能附着用户正在运行的进程。那是 Phase 3 的受管会话，不是把 Phase 1 的读取接口打开一个写开关。

`86c7241` 的报告把 PHASE 2 READINESS 写成 BLOCKED，理由是这些函数还没写。Phase 0 已经把 PHASE 2 IMPLEMENTATION READINESS 记为 READY：协议允许多个订阅者，两个独立客户端连过同一个 Runtime、同一个 Session，并收到同一次真实执行。未实现的客户端、接管接口和 Session Controller 是 Phase 2 的实施范围，不是开工前必须先有的功能。收口时没有新的协议或依赖证据把这个准备状态打回去。判定见第 14 节。

## 14. 真实窗口收口

验收二进制是 debug 构建，带 `tauri/custom-protocol`，前端资源打进二进制。为了不打开正在运行的生产 MuxLayer（pid 74991）和生产 `agentgate-serve`（pid 75025），这次构建临时把 bundle identifier 写成 `com.mengmian.agentgate.phase1accept`，数据目录因此落在独立的 Application Support 目录。源码里的 `tauri.conf.json` 已改回 `com.mengmian.agentgate`。工作目录是 `/tmp`，避免 debug 启动时把 `bindings.ts` 写回仓库。窗口标题是 MuxLayer，1280×800。模型网关芯片一直是「模型网关未启动」，没有点「启动」。

### 本机会话

第一次扫完是 `completed_with_errors`，343 个会话：Claude Code 241，CodeLeveler 93，Codex 9。身份 343，重复 0，设备前缀 `2cc18340`。两条错误都是缺 `-wal` 的 CodeLeveler 库。窗口里点「会话」后列表自己出现。三个 Agent 筛选、搜索、项目筛选、列表「加载更多」（50 再到 100）都在窗口里看过。没有运行证据的会话显示「当前运行态未知」，没有「进程运行中」。手动刷新后 `sessions_seen` 仍是当时的总数，列表没有闪成「还没有会话」，缺 `-wal` 的横幅还在。

验收过程中外部 Agent 继续写历史，重启前索引变成 348。重启同一个数据目录后，身份集合和设备前缀一致，重复仍是 0。

三个真实会话都打开过，原生 id 与索引前缀一致：

| Agent | 前缀 | 窗口里看到的 |
| --- | --- | --- |
| Claude Code | `25138010` | 助手、工具（Bash、Edit）、「加载更早」、运行态未知 |
| Codex | `01a1cfa4` | 切过来之后 Claude 的 id 消失，工具卡片是「工具」，其中有 wait |
| CodeLeveler | `56ab2b8c` | 记录状态 interrupted，助手和 shell_command 工具，「加载更早」后末尾角色还在，前面多出更早的一页 |

读历史时这个 Desktop 进程没有新建 TCP 连接，也没有拉起新的 Agent 进程。子进程只有启动时自带的 `caffeinate`。

本机会话的原始截图含有标题和路径，留在本机 `/tmp/muxlayer-phase1-accept/shots/`，不入库。

### 隔离夹具

`LEVELER_HOME`、`CLAUDE_CONFIG_DIR`、`CODEX_HOME` 指向 `/tmp` 里的真实格式目录。第一次扫描 4 个会话，同时报出缺 `-wal` 的库。另外三个 Agent 的会话仍在列表里。CodeLeveler 详情的原生 id 是 `fixture-leveler-1`，第一页从 `FIXTURE-USER-11` 开始，点「加载更早」后出现 `FIXTURE-USER-1`。带 `tool_result` 的用户记录显示为「工具」。

之后新增一个 Claude 文件，并给已有文件追加一行。刷新后会话数变为 5，新会话和追加摘要都出现在列表里。把其中一个 JSONL `chmod 000` 后再刷新，这一条变成 `permission_denied`，其余会话仍可读，缺 `-wal` 的错误还在。

`chmod 644` 不改变 mtime。当时的二进制把这条会话留在 unreadable：指纹相同就跳过重读；Codex 还会从文件中部接着读，读不到开头的 `session_meta`。这是 Phase 1 的缺陷。测试先锁住 Claude 和 Codex 的恢复，再改跳过条件：上次读失败时整文件重读。`cargo test --lib` 为 `1836 passed; 0 failed; 3 ignored`。用修好的二进制重新启动后，这条会话回到 readable，权限错误从横幅消失，缺 `-wal` 的库仍然报错，没有新建 sidecar。再重启一次，5 条身份和设备前缀 `67cf352a` 不变。

夹具截图在 `docs/evidence/muxlayer-remote-phase1/desktop/`。

### 只读

SQLite 使用 `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_URI` 和 `mode=ro`，再执行 `PRAGMA query_only=ON`。缺 `-wal` 时在 `sqlite3_open` 之前拒绝。JSONL 使用 `File::open`。没有 `immutable=1`，没有 checkpoint，没有改 schema，没有修用户的库。

本机目录在窗口验收前后各做了一次内容哈希：

| 变化 | 归类 |
| --- | --- |
| 已有数据库和已有 `-wal` 的哈希 | 没有变化 |
| 两个 Claude JSONL，inode 相同，分别增加 1873854 和 74784 字节 | 外部 Agent 在追加。前缀 `151ec7ba`、`3efe8c73` |
| 2 个 Claude JSONL 只有 mtime | 内容哈希未变 |
| 9 个已有 `-shm` 只有 mtime | 读 WAL 时的共享内存协调 |
| `devorder-87163aab4fea4f77` 在 17:20:47 新出现 1433792 字节的 `-wal` 和 32768 字节的 `-shm` | 当时启动的 Homebrew `leveler`（pid 39016）打开了这个库。Desktop 没有这个文件描述符 |
| `dogfood-8cad9d7ffee3e98e` | 仍然没有 `-wal`，也没有新 sidecar |

夹具在读取前后，业务文件哈希不变，没有新文件。可读库的 `-shm` 只有 mtime 变化。缺 `-wal` 的夹具库没有生成 sidecar。

### Phase 2

| 判定 | 结果 | 依据 |
| --- | --- | --- |
| PHASE 2 TECHNICAL FEASIBILITY | FEASIBLE | Phase 0 已用两个独立客户端连上同一个 CodeLeveler Runtime 和 Session |
| PHASE 2 IMPLEMENTATION READINESS | READY | 没有新的架构、协议或依赖阻断。客户端和接管接口留在 Phase 2 实现 |
| PHASE 2 IMPLEMENTATION STATUS | NOT STARTED | 本轮没有写 Unix socket 客户端、Session Controller、实时事件、提交、Steer、Cancel 或 Approval |

Phase 2 需要单独授权。本轮到此停止。

