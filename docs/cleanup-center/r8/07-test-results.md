# R8 自动化测试与静态检查结果

环境：macOS arm64，本地 `cleanup-center-r8` 工作树；无 push/无联网下载。以下均为 2026-12-31 实际执行结果。

## PASS

| 检查 | 命令 | 结果 |
|---|---|---|
| TypeScript | `pnpm exec tsc --noEmit` | PASS（0 error） |
| ESLint | `pnpm exec eslint src --max-warnings=0` | PASS |
| Prettier | `pnpm exec prettier --check "src/**/*.{ts,tsx,css}"` | PASS |
| 前端全量单测 | `pnpm exec vitest run` | PASS：81 文件 / 1138 用例 |
| UI CSS 约束 | `pnpm test:ui-css` | PASS：对比度 62 组，字号/焦点/动效约束通过 |
| R8 全盘发现核心测试 | `cargo test -p muxlayer-cleanup --test r8_full_disk_dev_test` | PASS：5/5（项目授权、home 噪声剪枝、显式目录不被噪声规则误剪、排除、根路径覆盖） |
| Cargo 锁测试 | `cargo test -p muxlayer-cleanup --test cargo_lock_test` | PASS：3/3（按 Cargo 1.98 行为校验 build-dir 锁缺失语义） |
| Tauri 清理集成测试 | `cargo test --manifest-path src-tauri/Cargo.toml --test cleanup_r7_test --test cleanup_fault_injection_test` | PASS：10 + 8 |
| Rust 格式 | `cargo fmt --check` | PASS |

说明：测试使用临时目录与夹具；`r8_full_disk_dev_test` 使用 `TempDir`，不访问或清理真实 HOME。

## 已知环境限制（非本次改动引入）

- `cargo test -p muxlayer-cleanup --no-fail-fast` 在当前机器不能全绿，均为基线既有、依赖外部工具链/环境变量的测试：
  - `r21_rust_test::pinned_toolchain_config_change_invalidates_plan`、`scan_rust_test`/`r22_unit_cleanup_test` 等假设本机装有 1.94.0/1.95.0 工具链，当前 rustup 仅安装 1.90.0/1.98.0/stable；
  - `.cargo/config.toml` 全局 `rustc-wrapper = "sccache"` 与测试内 `CARGO_INCREMENTAL=1` 冲突（需 `RUSTC_WRAPPER=` 运行）；
  - `ecosystem_test::pnpm_store_prune...` 需要隔离 HOME 下可运行的 pnpm；本机仅 corepack 缓存，未联网下载，使用指向缓存 `pnpm.cjs` 的临时 PATH 包装后该测试 PASS（4.61s）。
- 上述限制已如实记录；R8 触达的核心测试、前端全量、Tauri 清理集成和真实 Desktop 验收均通过。
