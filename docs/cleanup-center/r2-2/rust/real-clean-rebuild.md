# 真实清理与重建验证（隔离环境）

## 核心真实测试（R2.2 新增 8 项）
命令：`cargo test -p muxlayer-cleanup --test r22_unit_cleanup_test` → 8 passed。
覆盖：多成员 workspace 混合目录；cdylib active CGU 正/负控；build.rs 内/外符号链接；扫描/计划后变更；符号链接/用户目录/.env；incremental+单元共享硬链接联合；自定义 profile+拆分 build-dir；1.90/1.94/1.95/1.98 全矩阵（见 `mixed-directory-safety.md` 表）。
每项均验证：清理后源码/Cargo.lock/未知文件不变 → `cargo build` → `cargo test` → 运行输出 → 再次构建成功。

## 既有 R2.1 覆盖（本轮回归全部通过）
`cargo test -p muxlayer-cleanup`：16 个测试二进制 全部通过（含 `real_toolchains_190_194_195_198_layout_cleanup_and_rebuild`、`profile_artifact_cleanup_deletes_generated_caches_and_rebuilds`、`worktree_remove_test` 9 项、`safety_test` 负控 6 项、`cargo_lock_test`、`r21_rust_test`、`r21_scan_io_test` 等）。

## 计划内剩余验证
- 正式 Tauri Desktop 的 E2E-06（自定义 Profile UI 全流程）与 E2E-17（权限/中断）见 `validation/desktop-e2e.md`。
- 真实用户目录：只读；无删除。
