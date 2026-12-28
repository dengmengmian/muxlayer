# 磁盘占用与去重验证

- 逻辑大小：`metadata.len()` 求和；分配大小：`st_blocks * 512`（APFS 4 KB 最小块计入）；符号链接大小按 0、不跟随。
- 硬链接：每项目内按 `(dev, ino)` 去重计分配大小；跨项目共享的物理内容无法精确归属，按项目独立统计并在文案注明估算性质。
- `reclaimable_bytes` 仅计 `nlink <= 1` 的 blocks；Cargo 1.95 中 `.o`/`metadata.rmeta` 常被硬链接到 `deps/`（nlink=2），其 blocks 记入 `shared_hardlink_bytes`，不计可释放空间。`planned` 与 `freed` 使用同一口径。
- 不可访问目录：计入 `permissionDenied` 采样并将项目/扫描标记 `incomplete=true`；不会显示为 0 B 的完整结果（UI 顶部/详情有 Incomplete 提示）。
- 卷可用空间：执行前后用 `statvfs` 采样，`observedVolumeDeltaBytes` 仅作参考，UI/历史明确写“受其他进程、快照、打开文件影响，不是释放保证”。
- 测试：`tests/accounting.rs` 单元测试 hardlink/symlink/sparse；`tests/scan_rust_test.rs::component_classification_and_hardlink_dedupe`；`tests/plan_execute_test.rs::single_project_cleanup_removes_only_incremental_and_rebuilds` 验证 freed 与 planned 一致（排除共享硬链接）。
- 真实结果示例：alpha 2 units 计划 384 KB / 实际 freed 384 KB / 卷变化 +368 KB（参考）；batch 5 items 896 KB / 卷变化 +988 KB（参考）；wt-feature 84 KB / +64 KB；取消场景完成 1 项 28 KB + 部分完成 1 项 8.29 MB / 卷变化 +7.34 MB（涵盖共享硬链接 8 KB 不计）。
