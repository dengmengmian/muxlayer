# 原有功能交叉回归

- **桌面与应用启动**：隔离 debug `MuxLayer.app` 多次启动/重启成功；导航到 Model paths 等既有页面正常渲染；清理中心一级入口挂载正常；重启后 dev roots/设置/历史持久化。未修改系统代理、TUN、网络设置、正式安装或权限。
- **Rust Desktop lib 测试**：`cargo test --manifest-path src-tauri/Cargo.toml --lib --locked --offline` → **2205 passed, 0 failed, 5 ignored**（含既有 agent/model/network/clipboard/pet/迁移等全部单测与本轮 `cleanup::store` 4 个测试、specta 导出测试；e2e 前后均运行过，最终修复后再次全绿，日志 `evidence/logs/desktop-lib-test.log`）。
- **CLI 无 GUI 回归**：`cargo test --no-default-features --features cli --lib` → **1636 passed, 0 failed, 3 ignored**；`cargo clippy ... --lib -D warnings` 与 `cargo build --bin agentgate-serve` 成功（日志 `evidence/logs/cli-lib-test.log`）。
- **前端既有测试**：`pnpm exec vitest run` → **967 passed（70 文件）**；`pnpm test:ui-css` 62 对颜色检查通过；`pnpm brand:check`、`docs:download:check`、`scripts/check-version-consistency.sh`（全部 2.0.22）通过；`pnpm format:check`、`eslint . --max-warnings=0`、`tsc --noEmit`、`pnpm build` 全绿。
- **SQLite 迁移**：仅 `ensure_additive_tables()` 追加 4 张 `cleanup_*` 表，不改既有表/不 bump `user_version`；既有用户 DB（隔离 lab DB 已含此前数据）重复启动测试通过；store 参数化 SQL 审计。
- **既有 Gateway 代码**：未修改 Model/Agent/Network Gateway 业务逻辑；仅 `lib.rs` 注册命令/事件/setup 管理态、`migrations.rs` additive DDL、路由/导航/i18n 接线。
- **未执行的仓库重型检查**：未运行 Playwright smoke（Linux CI 用，本机无浏览器依赖/不做替代 Desktop 验收）、未跑完整 MeshVia workspace 全部集成/网络系统用例（本轮未改其代码）；`cargo deny` 基线对比见 `dependency-and-license-audit.md`，无新增问题。
