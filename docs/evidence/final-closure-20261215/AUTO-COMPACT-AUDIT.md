# R3 · 自动压缩与真实用量独立审计

## 边界

Agent 拥有上下文管理权；网关不得在未获明确授权时做语义压缩。保留自动压缩作为可选的兼容路径，但新配置默认关闭，旧库保留已有显式选择。

## 本轮变更

| 项 | 结论 | 证据 |
| --- | --- | --- |
| 默认关闭 | `CompactPolicy::default().enabled = false`；`gateway_settings` 新库迁移 v10 `auto_compact_enabled INTEGER NOT NULL DEFAULT 0`；前端 GeneralTab 默认 false；说明文案标注可选且计费 | `src-tauri/src/gateway/auto_compact.rs`、`migrations.rs`、`GeneralTab.tsx`；`test_get_gateway_settings` 断言默认 false；真实库 `default_auto_compact_enabled=false` |
| 旧库歧义披露 | 旧库已执行过 v10 时保留其存储值（可能是旧默认开启产生），不静默改写用户显式设置。升级后需在 Settings 确认该开关 | `migrations.rs` v10 注释；本报告显式披露 |
| 重复/提前压缩 | 仅当开启策略且历史估算超过窗口百分比阈值；每请求 `CompactScope` 记忆成功/失败摘要，failover 重试不重复调用；测试 `summary_usage_is_logged_and_scoped_for_failover` 只收到 1 次摘要请求 | `auto_compact.rs` |
| 模型窗口错误 | 对带 `[1m]` 等限定后缀的模型先剥离限定符查自定义窗口与能力表；`capabilities::context_window_for` 同步剥离 | `threshold_uses_base_model_for_qualified_ids`；`capabilities.rs` |
| 工具历史破坏 | 压缩保留 head + tail，中段摘要，不删除最近工具链语义；失败降级为带显式标记的硬截断并写 diagnostic event，不静默 | `auto_compact.rs` |
| 摘要用量缺失 | 每次真实摘要调用以 `MuxLayer` + `/internal/compact` 记入 `request_logs`（输入/输出/缓存 token 与价格），使全局统计与日预算可见；测试断言 3000/1000 token 与 cost>0、today_cost>0 | `auto_compact.rs`、`log_request_success`；测试同上 |
| 摘要并发 | 分块摘要由 `FuturesUnordered` 限制最多 2 并发；任一块失败后不再启动新请求并降级 | `auto_compact.rs` |
| 多次摘要调用 | 超长中段仍可能分多块调用（受 80k token/块约束），这是长上下文的必要成本；同一 transcript 在单请求内只计一次，跨请求不缓存摘要（避免陈旧摘要复用） | 审计结论；需用户显式开启并承担费用 |
| 预算联动 | 摘要成功即时写入 request_logs 并触发 `invalidate_cost_caches`，`today_cost_cached` 在 TTL 外刷新后计入日预算；真实预算拦截验证见 R5 G13 | `storage/request_logs/write.rs`、`stats.rs`、`budget.rs` |

## 验证

- `cargo test --lib gateway::auto_compact` 17 项通过。
- 全套 desktop lib 1928 项通过（含迁移/设置/预算/用量）。
- 真实网关 G13：9 次真实请求记录 input=20520、output=160、cost=$0.01058、cache_read=3584；设置极小阈值后下一条请求被预算拦截且不增加成功日志。

## 残余风险

- 旧库自动压缩值歧义只能披露，无法区分旧默认与用户显式选择。
- 预算拦截当前 HTTP 状态为 500（响应体明确含 Budget 信息并停止上游调用）；状态码语义建议后续收敛为 402/429 类，不影响“停止新请求”行为。
- 限定符窗口修复依赖模型基名匹配；未知自定义模型仍回落到默认阈值（开启时），但默认关闭后不主动触发。
