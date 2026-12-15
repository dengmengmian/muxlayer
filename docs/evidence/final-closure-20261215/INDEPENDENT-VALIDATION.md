# R6 · 独立复验记录

日期：2026-12-15。独立复验指实现完成后由独立命令/脚本重新执行，不是第三方人工验收。所有命令在当前工作树执行，候选 Release 产物单独构建并记录 SHA256。

## 工程门禁

| 门禁 | 命令 | 结果 |
| --- | --- | --- |
| 版本一致性 | `bash scripts/check-version-consistency.sh` | PASS（2.0.13） |
| 前端格式 | `pnpm format:check` | PASS |
| 前端 lint | `pnpm lint` | PASS（0 warning） |
| 前端构建 | `pnpm build`（catalog check + tsc + vite） | PASS |
| 品牌/下载文档 | `pnpm brand:check`、`pnpm docs:download:check` | PASS |
| 前端测试 | `pnpm test:run` | PASS：63 文件 / 522 测试；UI CSS 检查通过 |
| 浏览器冒烟 | `node scripts/test-playwright-smoke.mjs` | 输出 `Playwright smoke passed.`；本地系统 Chrome 下关闭阶段进程滞留需手动结束（未作为正式门禁阻断依据） |
| 快速开始 | `pnpm test:quickstart` | PASS（mock OpenAI-compatible，请求日志 200） |
| 前端生产依赖审计 | `pnpm audit --prod --registry=https://registry.npmjs.org --audit-level=low` | PASS：`No known vulnerabilities found` |
| Rust 格式 | `cargo fmt --manifest-path src-tauri/Cargo.toml --check` | PASS |
| Rust CLI clippy | `cargo clippy --manifest-path src-tauri/Cargo.toml --no-default-features --features cli --lib -- -D warnings` | PASS |
| Rust CLI 测试 | `cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --features cli --lib` | PASS：1553 passed / 0 failed / 3 ignored |
| Rust desktop clippy | `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings` | PASS |
| Rust desktop lib 测试 | `cargo test --manifest-path src-tauri/Cargo.toml --lib` | PASS：1930 passed / 0 failed / 3 ignored |
| bindings 漂移 | 全量 desktop lib 测试后检查 `src/lib/bindings.ts` | PASS（`git diff --exit-code -- src/lib/bindings.ts` 退出 0） |
| Rust 安全审计 | `cargo audit --no-fetch --stale`（本地 advisory DB） | PASS：0 vulnerabilities / 15 allowed warnings；DB 快照 2026-11-09；在线刷新 90s 超时，在线刷新受阻 |
| 额外 clippy（CLI bin） | `cargo clippy ... --bin agentgate-serve` | FAIL（3 条既有警告：print_literal、unnecessary_map_or、too_many_arguments，位于 `cli/serve.rs`，不在仓库 CI 命令内；未顺手改无关代码） |

## 真实链路复验

- `scripts/golden_journeys.py` 对候选 Release CLI：退出 0；G02/G03/G05/G13/G14 真实 DeepSeek 场景 PASS；G03 MiMo BLOCKED；G06 真实 failover PASS；G01/G04 等见 `GOLDEN-JOURNEYS.md`。
- 真实运行发现并修复：Codex 0.162.1 发送 `web_search` + 函数工具时 DeepSeek 返回 400（`other tools cannot be used together with deepseek_web_search`）。提交 `d216988` 修复转换路径与原生路径，并加回归测试；复跑真实 Codex 返回 OK，trace 记录降级诊断。
- 候选 DMG 隔离安装/重启：`scripts/verify_installed_candidate.py` PASS；真实用户 DB mtime/size 前后一致。

## 验证中修复的测试问题

| 问题 | 根因 | 处理 |
| --- | --- | --- |
| `parallel_owner_initialization_does_not_race_process_group` 高负载偶发清理超时 | 3s 有界清理期限在全套并行测试/64 并发 owner 下过紧 | 有界期限调整为 8s；初始化 setpgid 竞态修复保持；全套测试通过 |
| `test_l2_database_and_directory_permissions_are_private` 全套并行失败 | `session_store` 测试静态 L2 连接指向首次临时 HOME，后续测试切换 HOME 后写入旧路径 | 测试 helper 重置静态 L2 连接与清理计时；测试稳定通过 |

## 发现的风险（非本轮改动引入或未在本轮修复）

| 级别 | 风险 | 影响/复现 | 建议 |
| --- | --- | --- | --- |
| 中 | RustSec advisory DB 未能在线刷新（GitHub 网络超时） | 结论只覆盖 2026-11-09 本地快照；2026-11-10 之后新公告未覆盖 | 在 CI/有网环境重新运行 `cargo audit`，更新或删除豁免 |
| 中 | 剩余 6 条 RustSec ignore 含 Tauri updater Windows-only zip 4.6.1 | 恶意 symlink/大条目 zip 解压风险仅 Windows 更新流程；官方签名校验后仅解压官方 Release | 上游 updater 升级 zip 9 后删除豁免；补充签名校验回归 |
| 中 | 本地候选包 ad-hoc 签名、无 notarization、updater 产物跳过 | 候选包仅本机验证，不可正式分发；Gatekeeper/更新器不承认 | 正式发布走 CI 私钥签名/notarization |
| 低 | 日预算拦截返回 HTTP 500（响应体含 budget 说明），真实请求已阻止 | 客户端错误处理可能按 5xx 重试或告警 | 将 `DAILY_BUDGET_EXCEEDED` 映射为 4xx（如 402/429） |
| 低 | Playwright 冒烟脚本在本地系统 Chrome 下退出前进程滞留 | 门禁输出 PASS 但 shell 链可能挂起 | 改用直接 spawn vite preview + 显式退出，与 `capture_ui_states.mjs` 一致 |
| 低 | 旧库 `auto_compact_enabled` 历史默认值歧义 | 旧库若由旧默认开启保留 1，用户可能未显式选择 | 发布说明提示用户在设置页确认 |
| 低 | MuxLayer 操作账本与 generation 仅内存 | 桌面重启后未知操作需依赖 CodeLeveler durable receipt / 快照对账，无法跨进程延续 MuxLayer 账本 | 下一阶段将 command_id/fingerprint/unknown 状态持久化 |
