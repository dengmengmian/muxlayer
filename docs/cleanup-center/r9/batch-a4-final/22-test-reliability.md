# 自动化测试与可靠性

## 本轮修复
1. `rust_profile_test` sccache/incremental 环境失败（5 FAILED）：通过共享 `CargoFixtureEnvironment` 隔离用户配置与 wrapper，保持真实增量语义；5/5 通过，且额外验证了调用环境 `env -u CARGO_INCREMENTAL -u RUSTC_WRAPPER` 下同样通过。
2. `cleanup_r9_a3_incremental_test::single_project_change_reanalyzes_only_that_dependency_closure` 竞态：测试写文件后立即调用 `refresh_index_explicit`，而 FSEvents stream latency=0.1s，事件尚未进入 watcher queue，刷新被当作无变化走 no-change 快速路径，dev 模块被标 skipped。改为有界轮询显式刷新直到 `changed=true`（最长 2s，50ms 步长），不再依赖固定 sleep；测试通过。同一修复应用于新增 Large 增量测试。
3. 新增测试：cargo_fixture_env_test(5)、cargo_probe_cache_test(1)、process_trace_test(1)、app_light_discovery_test(1)、cleanup_r9_a4_large_incremental_test(1)，以及 r3_app/r4_smart 的证据态/规则差分断言。
4. 新增 Clippy 清理：query.rs 复杂元组改结构体；移除测试未用 import；cargo_fixture 冗余转换。

## 回验结果（本轮实际执行）
| 命令/范围 | 结果 |
|---|---|
| `RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-cleanup --tests --offline --no-fail-fast` | 38 个测试二进制，267 passed / 0 failed |
| `cargo test -p muxlayer-index --tests --offline` | 17+6+29+20+5+3 = 80 passed / 0 failed |
| `cargo test --manifest-path src-tauri/Cargo.toml --lib --offline` | 2308 passed / 5 ignored / 0 failed |
| cleanup 集成测试（fault_injection, r7, r9_a11_final, r9_a3_incremental, r9_a3_streaming, r9_a4_large_incremental, r9_final_stability, r9_global_plan, r9_unified, r9_a12_incremental） | 39 passed / 0 failed |
| `python3 scripts/cleanup-engine-audit/test_a3_coverage_report.py` | 3 passed |
| `pnpm exec tsc --noEmit` | PASS |
| `pnpm exec vitest run`（全量） | 83 files / 1148 tests passed |
| `git diff --check` | PASS |
| `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` | PASS |

## 未完成
- 关键 flaky 测试未做连续 20 次压力重复；`r21` 高负载偶发失败未复现/未定位根因。
- 前端 Apps 可见行富化/统一计划路由无组件测试（全量 vitest 83 files/1148 passed 已确认原有测试无回归）。
- Clippy 历史基线 99 条未清零；本轮 touched 文件新增告警已清零（不声称全仓 0）。
- 30 分钟 soak/长稳未执行。
