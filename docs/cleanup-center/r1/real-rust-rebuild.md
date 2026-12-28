# 真实 Rust 清理与重建

## 核心测试

`tests/cargo_lock_test.rs::real_incremental_units_validate_and_cleanup_rebuilds_tests_and_runs`：真实两次增量构建 → 验证多个 session → 手工 `user-notes.txt` 导致快照拒绝 → 合法 session 经 `delete_unit` 删除 → `cargo build` 重建成功 → `cargo test` 通过 → 运行二进制输出预期值。

## Desktop 真实临时项目

| 项目 | 清理前 | 计划清理 | 实际删除 | 清理后 | 重新构建/验证 |
|---|---|---|---|---|---|
| alpha（普通 Rust，debug 多次增量） | 2 incremental units 384 KB（分配），3.06 MB 项目总占用 | 384 KB（reclaimable） | 384 KB（freed，卷变化 +368 KB 参考） | 项目 ~3.06 MB、可清理 0（后经 batch/重建等状态变化）；源码/二进制/其余 target 保留 | `cargo build`、`cargo test`、运行二进制 PASS（batch 前）；alpha 重建后又被 batch 清理，项目仍可构建 |
| custom（自定义 target-dir + build-dir 双锁） | 2 sessions 528 KB reclaimable（allocated 624 KB，含共享硬链接） | 首次冲突场景 2 items skipped 0 B；后续独立计划 624 KB（3 units） | 冲突场景 0；正常 batch 中 custom 进入计划并被清理（具体字节计入 batch 896 KB） | custom-target/custom-build 保留，手动/未知文件保留 | 重建后工作正常（batch 前完成） |
| ws（Cargo Workspace 两成员） | workspace root incremental 2 units | 计入 batch | 计入 batch 896 KB 合计 | 成员/源码保留 | `cargo test`/build 通过 |
| git-demo / wt-feature（Git Worktree） | wt-feature 1 incremental unit 84 KB | 84 KB | 84 KB（卷变化 +64 KB 参考） | 工作树 `.env`、未跟踪/已修改文件、Git 分支/历史/注册不变 | 清理后构建 cache 可以重新生成（见 worktree test 校验 Git 只读）；Worktree 行变回 Clean build cache? 实际 UI 刷新 |
| 取消场景 slow（含真实 1 unit + 30,004 文件合成合法 session 计时） | slow 2 units；合成 session 30,004 白名单文件 117 MB 分配 | 117 MB 预估 | 完成真实 unit 28 KB；合成 session 已删除前若干文件后取消，8.29 MB freed（部分完成） | 未删除文件全部保留（目录及剩余文件）；已完成 unit 移除 | 用户界面显示 Cleanup cancelled / Partially completed，不恢复已删除项 |

批量清理 5 items 合计 896 KB 来自 alpha / custom / ws / git-demo(main) / wt-feature 中符合条件者；被保护/构建中的项目在计划中被 skip。

## 说明

- 所有测试项目位于 `/tmp/muxlayer-cleanup-center-r1-lab/root/`，由本轮创建并带 `LAB_MARKER`；未触碰任何真实用户项目。
- 卷可用空间变化仅作参考；以上“实际删除”为 freed（nlink<=1*blocks*512）口径，与计划一致。
