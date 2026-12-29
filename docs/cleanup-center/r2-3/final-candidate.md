# 最终候选与集成

| 项 | 值 |
|---|---|
| 起始 main | `8c6fe6891ca8bbf0dbda19393d1e29dafb3bf357` / tree `8621b75aaee4415c672e16d6bd28f736fa7fa605` |
| 开发分支 | `cleanup-center-r2-3` |
| 关键提交 | `e9b6913`（安全/性能/前端收口）、`646889a`（验收修复：Git 权限分类 + 硬链接文案） |
| 最终候选 | `646889af4e55593e6844ee1fba66c110da601d06` / tree `4e001f1005f48b45e8ff38ed780a7a91475d85ae` |
| 构建 | `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r2-3-lab pnpm tauri build --debug --bundles app --no-sign --config '{"bundle":{"createUpdaterArtifacts":false}}'`；exit 0；2026-12-29T04:43:50Z→04:44:26Z |
| 应用 | `src-tauri/target/debug/bundle/macos/MuxLayer.app`（168.84 MiB） |
| 主二进制 SHA-256 | `b127b39ab83769f987b0dde94d9fe3eeee5dde12bd0de7dbedf167464ec956fe` |
| 数据目录 | 隔离 HOME 下 `com.mengmian.agentgate.cleanup-r2-3-lab`（未连接正式 DB，未替换 /Applications） |
| 最终候选桌面复验 | E2E-23/10/29/27/30/36/18 + 视觉/键盘/i18n/跨模块冒烟；核心 128 tests、前端 1092 tests、Tauri cleanup 7、fmt/check/clippy/tsc/eslint/prettier/build 全通过 |
| 主线集成 | **未合入**（遵守 F3/F4：严格最终候选完整 36 场景重放未满足，因此不擅自合入 main）。本地 `main` 保持 `8c6fe68` / tree `8621b75a`；开发分支 `cleanup-center-r2-3` 保留，候选 `646889a` + 文档提交可随时评审后 ff-only 集成。 |
| 最终 Git 状态 | 产品候选 `646889a`（tree `4e001f60…` 的前缀已记录）；文档提交仅含 `docs/cleanup-center/r2-3/`，不改产品/构建输入；分支未合并故未删除。 |
| 临时清理 | 已停止最终隔离 app（TERM 后进程退出）；无 lab 残留进程。已删除本轮 `/tmp/muxlayer-cleanup-center-r2-3-r23-20261229-0945`（1,124,824 文件 / 1.80GB logical）与 `/tmp/muxlayer-cleanup-center-r2-3-probe`（264 文件 / 78.6MB logical）及 30 个本轮 /tmp 日志/标记；df 可用空间 149.43GB→155.67GB，回收 6,387.8 MiB。未删用户项目/缓存/工具链/正式 DB/正式 App；`/Applications/MuxLayer.app` 与真实目录未动。保留最终 `.app`、仓库测试、正式文档与本地忽略证据。 |
