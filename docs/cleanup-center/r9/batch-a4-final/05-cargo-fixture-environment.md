# F1-04 Cargo 测试夹具环境隔离

## 根因
本机 `~/.cargo/config.toml` 配置 `build.rustc-wrapper = "sccache"` 与 `incremental = true`；sccache 拒绝 incremental 编译（`sccache: incremental compilation is prohibited`）。多个 cleanup 集成测试直接 `Command::new("cargo")` 且未隔离用户环境，导致真实的 `rust_profile_test` 5 个用例全部失败。

## 修复
- 新增共享夹具 `crates/muxlayer-cleanup/tests/common/cargo_fixture.rs::CargoFixtureEnvironment`：
  - 每个夹具独立临时 `CARGO_HOME`（不复用/修改用户 `~/.cargo`），使用生产 `rustmod::sanitized_env` 与 `resolve_cargo_program` 固定已安装工具链并直接调用工具链 cargo；
  - 显式清空 `CARGO_BUILD_RUSTC_WRAPPER` / `CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER` / `RUSTC_WRAPPER` / `RUSTC_WORKSPACE_WRAPPER`；
  - 默认 `CARGO_INCREMENTAL=1`（保持真实增量语义），可 `with_incremental(false)`；默认离线；移除继承的 `CARGO_TARGET_DIR` / `CARGO_BUILD_TARGET_DIR` / `CARGO_BUILD_BUILD_DIR`，可显式 `with_target_dir`；
  - 支持 `with_user_env` 模拟用户 shell 变量，隔离覆盖始终最后生效；
  - 保留项目自身 `.cargo/config.toml` 的 `build-dir`/`target-dir` 能力（split build-dir 测试）。
- 接入：`rust_profile_test`、`cargo_lock_test`、`plan_execute_test`、`scan_rust_test`、`r21_rust_test`、`r22_unit_cleanup_test`、`r23_ownership_test`、`r23_hardening_test`、`worktree_test`、`worktree_remove_test`；`src-tauri/tests/cleanup_r9_a3_incremental_test.rs` 的 cargo metadata 能力检测改用 sanitized env。
- 未修改用户 `~/.cargo/config.toml`、未切换默认工具链、未删除缓存、未联网安装、未跳过任何测试。

## 验证
- `rust_profile_test`：5 passed（在 `RUSTC_WRAPPER= CARGO_INCREMENTAL=0` 与 `env -u CARGO_INCREMENTAL -u RUSTC_WRAPPER` 两种调用环境下均 5/5 通过）。
- 新增 `cargo_fixture_env_test`：5 passed，覆盖用户 sccache/wrapper spy 不执行、继承 incremental 0/1、用户 target-dir 不重定向、split build-dir、项目局部 wrapper 禁用、显式 target-dir、4 个并发夹具（中文+空格路径）。
- 所有上述 cleanup 集成测试在完整回归中通过（共 267 passed）。
