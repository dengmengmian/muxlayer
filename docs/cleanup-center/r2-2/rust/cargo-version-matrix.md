# Cargo 版本矩阵（R2.2 复验）

| Cargo | 版本识别/布局 | R2.2 单元清理真实验证 | 结论 |
|---|---|---|---|
| 1.90.0 | legacy target（metadata 无 build_directory）；`lib-<x>`/`test-*`/dot rcgu；`.cargo-lock` | 隔离真实 `rust-toolchain.toml=1.90.0` 构建→清理→重建→测试→运行 PASS | 开放 |
| 1.94.0 | `build_directory`；同上命名 | 同上 PASS | 开放 |
| 1.95.0 | 同上（stable） | 同上 PASS + mixed/自定义 profile/拆分 build-dir/cdylib 测试 | 开放 |
| 1.98.0 | 同上，三锁文件 | 同上 PASS | 开放 |
| 其他/未知 | — | 只读（`cargo_version_verified=false` 不出单元资产） | 只读 |

关键兼容点（本轮实现处理并验证）：
- 指纹标记命名：`bin-<x>`、`lib-<x>`、`test-<x>`、`test-integration-test-<x>`、`test-lib-<x>`、`test-bin-<x>`、`example-<x>`、`build-script-*`、`run-build-script-*`、`output-*`，可选 `dep-` 前缀与 `.json` 配对；1.90–1.98 一致（测试跨四版本）。
- cdylib/staticlib：四版本均可能产生 active 格式 CGU + 未哈希最终输出；用多信号对象证据处理；1.95 隔离测试。
- `test-lib-*`/`test-integration-test-*` 目标名还原（集成测试 artifact 名不带 `integration-test-` 前缀）已由真实 1.90–1.98 与测试验证。
