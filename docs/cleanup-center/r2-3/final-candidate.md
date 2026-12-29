# Final Candidate, Build & Integration

| 项 | 值 |
|---|---|
| 起始 main（本轮恢复时） | `8d41582bac6d275da46bde7254f11305b3f70c81` / tree `7c6f8867d31d09e8554842d5cbd4ff50c7b01182`（已含本地 R2.2 与上游截图/透明代理） |
| 开发分支 | `cleanup-center-r2-3` |
| 合并 main 入分支 | `d9f895b`（无冲突） |
| 最终产品候选 | `c3f85d8041d117239d104efe7627901195656be4` / tree `c7b557ce637343025d0b458d2cf35c23571fd533` |
| lock 身份 | Cargo.lock `47ff8476fe0d10ee197b9f7fddd7e0cd455aa5a5d4e5c4b24aa7bc465b489eb7`；src-tauri/Cargo.lock `33f8ea318af25c1173c2f2d8a74636c17a11db5c9091e177d22d4f3caca35316`；pnpm-lock `5a2757b50fd95cb74c3295c5178c486998aec66546616377ba9bc2889281de58` |
| 最终 debug 构建命令 | `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r23-final pnpm tauri build --debug --bundles app --no-sign --config '{"bundle":{"createUpdaterArtifacts":false}}'`；exit 0；2026-12-29T05:58:32Z→05:59:39Z |
| 最终 debug `.app` | `src-tauri/target/debug/bundle/macos/MuxLayer.app`（169.13 MiB） |
| debug 主二进制 SHA-256 | `d75788551b8da4898111838d0bbbf17acfa83453ce507853deee340ae5a959a8` |
| 36 场景依据 | 全部在 `c3f85d8` / `d7578855…` 上真实执行 |
| 隔离数据目录 | `com.mengmian.agentgate.cleanup-r23-final`（HOME 在 `/tmp/muxlayer-cleanup-center-r2-3-final-20261229-a`） |
| 最终 Release 性能 `.app` | `src-tauri/target/release/bundle/macos/MuxLayer.app`（51.21 MiB）；主二进制 SHA-256 `a8aa90589070e93b44bc12e2e7582a53f64adbe2d3e1de63319a03f0ed2d2409`；同源码 `c3f85d8`，非发布 `--no-sign` |
| 本地 main 集成 | 已执行 `git merge --ff-only cleanup-center-r2-3`：main `8d41582` → `467d363ecd8a5879f63dbd196919f69e2b00927b` / tree `c23c8cc65aa955b698139ad6292b02f019376c80`；之后仅 main 上 docs-only 收尾提交；详见 integration.md 与 final-closure.md |
| 合入后复验 | 复用同一 debug `.app`（产品源码零差异），main 上 core/Tauri cleanup/frontend cleanup 测试通过 + 隔离冒烟 1 项 4.00 KB 清理 Completed、history 19→20、正常退出 |
| 发布限制 | 未签名/未公证；未读取或伪造 Updater 私钥；未替换 `/Applications/MuxLayer.app`；未 push/PR/Tag |
