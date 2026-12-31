# R9 性能与验证结果

## 本轮未执行完整性能基准

R9 要求的原生枚举 / SQLite 索引 / FSEvents / USN / Desktop 性能目标均未实施，因此不能给出“R9 后”性能数字，也不复用审计阶段 PoC 数字作为产品结果。

## 已执行的验证命令与结果

| 命令 | 结果 |
|---|---|
| `RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-cleanup --offline --no-fail-fast` | 213 passed / 0 failed（一次完整运行；负载高时曾观察到 `git_tracked_node_modules...` 与 `r21_rust_test::pinned_toolchain_config_change_invalidates_plan` 偶发失败，单独或再次完整运行通过，原因尚未完全定位） |
| `CARGO_BUILD_RUSTC_WRAPPER="" CARGO_INCREMENTAL=0 cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` | 通过（0 error；有 2 个非 Unix 未使用函数警告） |
| `./node_modules/.bin/tsc --noEmit` | 通过 |
| `./node_modules/.bin/vitest run src/pages/cleanup/R8Fixes.test.tsx src/types/cleanup.test.ts` | 2 files / 10 tests passed |

## 测试环境限制

- 本机 Rust 工具链：`1.90.0`、`1.98.0`；缺少 `1.94.0`、`1.95.0`。`r21_rust_test` 的多工具链实跑因此显式 skip（未自动安装/切换默认工具链）。
- 隔离 HOME 下 `pnpm` corepack shim 需要联网下载 pnpm，测试环境无网络；`ecosystem_test::pnpm_store_prune...` 显式打印 skip，不视为通过。
- 用户 `~/.cargo/config.toml` 设置了 `rustc-wrapper = "sccache"` 与 `incremental = true`；测试 spawn cargo 时显式覆盖，避免环境耦合。
