# T1/T3 Cargo 构建锁与并发互斥验证

## 环境与实测事实（Cargo 1.95.0 / macOS APFS）

- 锁文件：`<profile>/.cargo-lock`（常规文件，0 字节），`cargo build/check/test/release/--profile ci` 在构建期间以 flock 持有；构建结束后锁文件保留、flock 释放。
- 自定义 `build.build-dir`（`.cargo/config.toml`）：target-dir 与 build-dir 的 profile 目录各有一把 `.cargo-lock`；真实构建期间**两把锁都被持有**（测试中先释放 build 锁，Cargo 仍被 target 锁阻塞，释放第二把后才继续）。
- 非阻塞探测：`flock(LOCK_EX|LOCK_NB)` 在构建持有期间返回 EWOULDBLOCK(errno 35) → `LockState::Building`；空闲时成功 → `Idle(FileIdentity)`（dev/ino 等）；文件缺失/不可读/非普通文件/异卷 → `Unknown`，保守阻止清理。
- 锁身份快照：计划阶段记录锁文件身份；执行持锁前复核身份，被替换（删除重建/改成目录等）→ `IdentityMismatch` 跳过。
- 只支持已验证的 Cargo 1.95.x（`VERIFIED_CARGO_MINOR=95`）；其他版本仅只读展示、不开放清理。

## 真实测试（`tests/cargo_lock_test.rs`，3 个测试通过）

| 测试 | 验证内容 | 结果 |
|---|---|---|
| `real_cargo_build_holds_lock_then_releases_and_guard_blocks_build` | 真实 `cargo build`（build.rs 休眠 500ms）期间 probe 观察到 `Building`；结束后 `Idle`；Cleanup 通过 `acquire_lock` 持锁后启动真实 `cargo build`，Cargo 等待 >500ms 不退出；释放后构建成功 | PASS |
| `custom_build_dir_exposes_two_locks_and_build_waits_while_held` | target-dir/build-dir 分离时两把锁均存在；仅持 build 锁 Cargo 仍等待；两把锁释放后才完成构建 | PASS |
| `real_incremental_units_validate_and_cleanup_rebuilds_tests_and_runs` | 真实双次增量构建后手工放入 `user-notes.txt` 的 session 校验失败；合法 session 经 `delete_unit` 删除，随后重建/测试/运行通过（见 `real-rust-rebuild.md`） | PASS |

## 桌面端真实冲突场景

- 生成计划后启动真实 `cargo build`（`custom` 项目慢 build.rs），在计划对话框确认 → 后端执行前复核检测到构建锁占用，2 个 items 全部 `Skipped / Target is building — skipped`，0 字节删除（`cargo-lock-test` 之外的 Desktop 实测，见 `desktop-e2e.md` E2E-08 与 `shots/22b-build-in-progress-plan.png`、`23-build-conflict-result.png`）。
- 扫描期间 Cargo 正在构建的项目 → 项目状态 `Building`，Rust rows 标为 blocked，不允许选择。

## 未验证 / 不支持边界

- 未验证其他 Cargo 版本、其他平台（Linux/Windows）是否使用相同锁协议；代码对非 1.95.x 只读。
- Cargo 内部对 `check/test/bench` 的锁文件路径与行为仅通过同一个 `.cargo-lock` 约定 + 真实 `build` 验证；没有逐一真实并发跑 `test/check`。
- 不检测非 Cargo 写入者（编辑器/脚本），以精确内容快照 + 逐文件身份复核 + 目录身份复核缓解；最终目录替换窗口无法完全消除（`delete_unit` 最后 `unlinkat(REMOVEDIR)` 前复查 leaf 身份，若被替换/新增文件则保留）。
