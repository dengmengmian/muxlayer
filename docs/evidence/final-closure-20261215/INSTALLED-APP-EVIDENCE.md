# R5 · 候选 Release 安装包与隔离安装 App 证据

## 构建产物

| 产物 | 路径 | SHA256 |
| --- | --- | --- |
| 候选 DMG 安装包 | `src-tauri/target/release/bundle/dmg/MuxLayer_2.0.13_aarch64.dmg` | `f1fb60cf82f0f72d43d70fd7a6c6b853c9d354eba448d63ece15d7b92bd3190d` |
| Release CLI（也是 App 内置 sidecar） | `src-tauri/target/aarch64-apple-darwin/release/agentgate-serve` | `9a4ee2e6ff32428d12a2ea3989e0fb2b69fcdfd6f9265955f8e2bd9b08e5ed08` |
| App 主程序 | `src-tauri/target/release/bundle/macos/MuxLayer.app/Contents/MacOS/agentgate` | `bad7d3b1e8fce98b4b2bdd9987984eef1582d215ddc9d97ebf311c8c69435205` |
| App 内置 sidecar | `.../MuxLayer.app/Contents/MacOS/agentgate-serve` | `9a4ee2e6ff32428d12a2ea3989e0fb2b69fcdfd6f9265955f8e2bd9b08e5ed08`（与 CLI 一致） |

版本：2.0.13；候选产品源提交：`9d2c5b1`（`d349a43..9d2c5b1` 包含全部产品修复；证据脚本/报告为后续本地提交）。

构建命令：`bash scripts/prepare-desktop-cli.sh && pnpm tauri build --bundles app,dmg --ci --config '{"bundle":{"createUpdaterArtifacts":false}}'`。本地无 Tauri 更新器私钥，首次按正式配置构建会生成 `.app`/`.dmg` 后在 updater tar.gz 签名步骤失败；本轮用配置覆盖跳过 updater 产物后构建成功。**签名状态：ad-hoc linker-signed，未做 Apple Developer ID 签名与公证**，不能作为正式公开发布包。

## 隔离安装与重启恢复

脚本：`python3 scripts/verify_installed_candidate.py --dmg ... --out docs/evidence/final-closure-20261215/installed-app.json --screenshot docs/evidence/final-closure-20261215/screenshots/installed-app.png`。

| 检查 | 结果 |
| --- | --- |
| 从 DMG `hdiutil attach -readonly` 拷贝 App 到临时目录（未写 `/Applications`） | PASS |
| 隔离 `HOME` 启动 App，数据库创建于隔离 HOME/Library/Application Support/com.mengmian.agentgate | PASS |
| 隔离环境默认 `auto_compact_enabled = 0` | PASS |
| 用 App 内置 `agentgate-serve` 添加 `Installed DeepSeek` | PASS |
| 停止后用同隔离 HOME 重启 App，服务进程存活、`Installed DeepSeek` 与默认 `DeepSeek` 持久化、自动压缩仍为 0 | PASS |
| 真实用户数据目录 DB 前后 mtime/size 不变（未触碰用户数据） | PASS（1797309952650068007 ns / 129736704 bytes 前后一致） |
| 真实候选窗口截图 | PASS：`screenshots/installed-app.png`（显示 MuxLayer v2.0.13、概览、Installed DeepSeek、网关未启动初始态） |

原始结果：`installed-app.json`。说明：截图证明候选 App 在隔离用户环境真实启动并渲染；真实业务请求由 Release CLI + 真实 DeepSeek/Codex/Claude 在 `golden-journeys.json` 中验证，未通过自动化点击该 App 窗口完成设置（G01/G05 真实 GUI 点击仍为 PARTIAL/NOT_TESTED）。
