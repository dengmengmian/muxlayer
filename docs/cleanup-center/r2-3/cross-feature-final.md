# Cross-module Regression — Final Candidate

- Tauri 全量测试（最终候选 `c3f85d8`，隔离 HOME）：`cargo test --manifest-path src-tauri/Cargo.toml --locked`：**2294 passed / 0 failed / 12 ignored**（lib 2215 + integration tests；覆盖 gateway routes/transform/provider selector、model_capability、agent_gateway service/codex、network local proxy/service_flow、MCP、storage/migrations/request_logs/pricing、settings、screenshot 等模块）。其中 service_flow 47 passed/5 ignored 真实本地 HTTP proxy 测试覆盖本地受控请求/失败/恢复/认证路径。
- 最终候选真实 Desktop 隔离实例页面加载：线路、供应商、请求、会话、Agent 互调、扩展（MCP/Skills/Instructions）、网络、客户端、设置全部加载正常；设置语言中文/English、深浅色切换并持久化；SQLite 隔离迁移、snapshot、cleanup_history（19 条）重启恢复；Agent Gateway CLI 未安装安全提示；未调用真实付费 Provider/真实外部消息/真实代理/用户凭据。
- 清理并发：最终候选 E2E 大规模扫描/清理/取消/崩溃恢复期间页面可交互（E2E-24 plan关闭、E2E-25 progress/result、E2E-26 cancel、E2E-27 crash restart、E2E-30 snapshot/local refresh），无全局事件通道阻塞、无 SQLite 长期锁、无无关进程被杀。
- 模型网关真实外部调用/真实付费 Provider、真实用户 Agent 会话未执行（环境/安全边界），由 Tauri 全量单测的本地受控服务覆盖；正式发布签名/公证/Windows/Linux 未覆盖。
