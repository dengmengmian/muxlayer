# 本地 main 集成

- 集成前再次确认：main HEAD 仍为 `81978df22569c26c558e25f77bd133900c4442f2`，无新增提交。
- **发现并发未提交修改**：主工作区在我们开发期间出现 22 个与本轮无关的修改文件（`crates/meshvia-desktop/*`、`crates/meshvia-gateway/*`、`crates/muxlayer-native-tun/*`、`crates/muxlayer-network/src/transparent_stub.rs`、`src-tauri/native/transparent_host.m`、`src-tauri/src/app/{agent_gateway,bundled_cli,commands/network,transparent_host}.rs`、`src-tauri/src/gateway/session_store.rs`、`src-tauri/src/models/route_profile.rs`、`src-tauri/src/session_host/leveler_*.rs` 等），时间戳 20:02–20:11，内容涉及跨平台编译/网络透明桥等，非本轮创建。已逐文件确认与本轮 diff **零交集**；未修改、未暂存、未回退、未清理这些修改，原样保留。
- 集成方式：在主工作区执行 `git merge --ff-only cleanup-center-r1` → **fast-forward**（无 merge commit，无冲突）。
- 最终 main HEAD：`73018843313012d4c8e1dac5c955e64aa2a7a234`
- 最终 main tree：`792814520b07d4c8e73e4a2c6673c9e0345d335a`（与已验收候选 tree 完全一致）
- 集成后 main 提交序列：`7301884`（docs）→ `c3bf179`（feature）→ `81978df`（基线）。
- 后续 docs-only 提交：把 `final-candidate.md`/`main-integration.md`/`temporary-cleanup.md`/`final-gates.md` 等记录同步到被跟踪的 `docs/cleanup-center/r1/`（仅 markdown，不改任何运行时代码/配置）；该提交在 main 上的实际 HEAD 见最终汇报/本地记录，运行时树仍等价于 `7928145`（仅 docs 路径差异）。
- 集成后核验：main `HEAD^{tree}` 与候选 tree 相同，因此复用候选的完整测试证据（desktop/CLI/core/frontend 全绿）并已执行基于该树的实际 Desktop 冒烟（见 `final-candidate.md`）。主工作区由于上述并发未提交修改仍显示 22 个 modified（非本轮；本轮提交文件均与 HEAD 一致）；未执行会覆盖/清理它们的分支操作。
- 未 push、未创建 PR/Tag/Release、未替换本机正式安装版本、未改系统权限/网络。
