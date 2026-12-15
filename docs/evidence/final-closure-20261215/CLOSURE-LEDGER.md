# MuxLayer 2.0.13 · 最终收尾台账（R0 / R1）

日期：2026-12-15。范围：`d349a43..9d2c5b1` 加本轮证据提交；全部为本地提交，未 push、未打 tag、未覆盖 `/Applications/MuxLayer.app`。

## R0 工作区与提交审计

| 项 | 结论 |
| --- | --- |
| 局部基线检查点 | `298472a` `修复桌面端交互与网关稳定性问题。` |
| 本轮候选提交 | `eaf8f5c`（审计修复与 2.0.13 版本）、`d216988`（真实 Codex + DeepSeek 工具冲突修复）、`9d2c5b1`（黄金链路脚本）；证据与报告为后续本地提交 |
| 变更映射 | 113 个文件全部对应前序评审修复、R1 条目、R2 契约修复、R3 自动压缩策略、R5 验收入口或 2.0.13 版本文档；无无关目录搬迁或架构替换 |
| 密钥/私有数据扫描 | `git diff d349a43..HEAD` 新增行扫描 `sk-*`、`ANTHROPIC_AUTH_TOKEN=`、私钥头、GitHub/Slack token：无真实密钥；命中仅为测试常量、环境变量名与本地 stub key |
| 其他 Agent 工作 | 未修改 `CodeLeveler` 仓库；未触碰运行中的用户进程与已安装应用；另有一空闲会话进程，未交集 |
| 安装包 | 仅写入仓库 `src-tauri/target/.../bundle`；未覆盖 `~/.muxlayer`、`/Applications` 或用户数据库 |

## R1 缺陷收尾逐项

| # | 要求 | 状态 | 证据 |
| --- | --- | --- | --- |
| 1 | `cargo audit` / `pnpm audit` 实际通过 | PARTIAL | `pnpm audit --prod --registry=https://registry.npmjs.org --audit-level=low`：`No known vulnerabilities found`。`cargo audit --no-fetch --stale` 退出 0、0 漏洞、15 条 allowed warning；本地 RustSec DB 快照为 2026-11-09，在线刷新在 90s 网络超时，无法声称使用 2026-12-15 最新公告库。6 条 ignore 均带理由（plist/quick-xml 与 Tauri updater 的 Windows 专用 zip 4.6.1，官方签名更新包场景）。`react-router-dom`、`rusqlite/r2d2_sqlite`、`rustls-webpki`、`zstd` 等已升级 |
| 2 | 进程 owner 并行初始化偶发失败根因 | FIXED | 根因：子进程在 gate 前调用 `setpgid(0,0)` 与父进程 `setpgid(root,root)` 竞态。移除子进程调用，父进程在放行 gate 前同步建立进程组；高负载下 3s 清理期限会误报，调整为有界 8s。回归测试 `parallel_owner_initialization_does_not_race_process_group`（2×32 并发）与全套 1928 个 desktop lib 测试通过 |
| 3 | HTTP 400/404 连接测试误判成功 | FIXED | `connection_probe_success(status) = status.is_success()`；测试 `connection_test_rejects_http_400_and_404_as_failure` |
| 4 | 连接测试遵循真实客户端协议与目标模型 | FIXED | `test_tool_connection` 改为按默认路由 profile 构造 `openai_responses` / `anthropic_messages` / `openai_chat_completions` 探测，携带路由模型覆盖值并请求真实网关路由；测试 `tool_connection_probes_follow_each_protocol_and_route_model` |
| 5 | 全局 Active Provider 与协议路由互不覆盖 | FIXED | `route_profiles::set_active_provider` 仅改 profile；`providers::set_active` 仅迁移仍跟随旧全局值的 profile；回归测试 + 真实网关 G05 通过 |
| 6 | QuickSetup 部分成功判定为完成 | FIXED | 能力探测失败计失败；所有选中客户端均成功才完成；重试仍激活供应商；Vitest 15 项通过 |
| 7 | MCP 重命名冲突/原子/回滚 | FIXED | `mcp::rename` 单文件原子重写、冲突校验、保留 env/兄弟服务；旧文件不存在返回 NOT_FOUND；Rust 与 Vitest 覆盖 |
| 8 | 后台模型探测覆盖手选模型 | FIXED | `providerAutoSetup` 不再写 `default_model`/`reasoning_model`，仅持久化 `supported_models` 与能力矩阵；测试更新 |
| 9 | Agent Gateway Service 与 Manager 状态一致 | FIXED | 轮询时 `overview.service = next.agent`；Vitest 15 项通过 |
| 10 | 流式错误/取消统一终态 | FIXED | messages/chat/sse 增加客户端断开（499）与上游流错误（502）终态，不再静默返回成功；145 个路由测试与真实流式探针通过 |
| 11 | DeepSeek 不支持 `web_search` 显式诊断（含真实 Codex） | FIXED | 转换路径在模型不支持/能力矩阵关闭/与其他工具并存时丢弃 `web_search` 并写入 `CapabilityDegradationEvent`；真实 Codex 暴露的 `deepseek_web_search` 与其他工具冲突已定位并修复（混合工具回落转换并记录 `deepseek_web_search_requires_exclusive_tools`），原生路径也禁止混合直通；真实 Codex CLI 经网关返回 OK 且日志 trace 含诊断 |
| 12 | 安全发现根因复现与回归测试 | FIXED | L2 `sessions.db` 0600/目录 0700 测试并修复测试间静态连接隔离；导出脱敏覆盖嵌套 route_decision/error_mapper；`ProviderConfig::sanitize` 跳过 ≤4 字节 key 避免污染响应；未见硬编码真实密钥 |
| 13 | 保留流式首字节/空闲超时，不强加总超时 | PRESERVED | 本轮未改流式超时配置；新增代码仅处理终态记录 |
| 14 | 保留历史模型映射/设置 | PRESERVED | 自动压缩迁移不重写旧库显式值；providerAutoSetup 保留手选模型；路由 profile 独立选择不迁移；旧别名映射未改 |
| 15 | 本地检查点/不推送 | DONE | 仅本地 git commit；无 push、无 tag、无 release 发布 |

## 已知风险与未闭环

- RustSec 在线刷新网络超时，最终安全门禁应在 CI/有网环境重新运行最新 DB 的 `cargo audit`；当前结论只覆盖本地快照 + 已记录豁免。
- 预算超限当前从网关返回 HTTP 500（错误体含 budget 说明），真实请求被拦截且不落到上游；状态码语义可后续收紧，本轮未改错误映射。
- `agentgate-serve` 二进制单独跑 clippy 时存在 3 条既有警告（`serve.rs` 空格式字面量、`map_or`、参数数量），不在仓库 CI 的 `--lib` / `--all-targets` 门禁内，本轮未顺手重构无关 CLI 代码。
