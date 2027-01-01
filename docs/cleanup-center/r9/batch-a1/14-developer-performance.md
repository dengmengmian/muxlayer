# 14 开发清理性能（Batch A.1 状态）

- 本批次未改写 `scan.rs` / `worktree.rs` / `rustmod.rs` 的扫描与子进程策略；仅将 dev 扫描绑定协调器 resolved 范围与排除集合，并无变化时复用 `dev_scan_reusable()`。
- 实测（只读 HOME，release，机器存在负载）：wall 49.31 s、RSS 228 MB、子进程 555（cargo metadata 49 + git/工具/生态探针）、1306 项目 / 96 仓库 / 106 worktree / 424 候选；错误 permission_denied 2、metadata_failed 6、incomplete=true。
- 目标：≤15 s、<200 子进程 —— **FAIL**。后续需要 Git 仓库级批量探测、工具探针缓存、项目元数据复用以及 discovery/sizing 基于统一 Inventory 的改造。
- 证据：`evidence/real-dev-scan.json`；既有 Workspace metadata 复用与安全边界（不运行 build.rs/项目脚本/联网/rustup proxy）保持不变。
