# 构建单元级清理实现与行为

## 触发与 UI
- 当 profile 的整组校验被内容级 blocker 阻止（例如 deps 存在未归属文件、build 内符号链接、stale CGU 等）且不存在通用阻塞（构建中、共享构建目录、未验证工具链、命中保护规则）时：
  - 生成 `rust_build_artifacts` 资产与 `unit_artifacts` 行（Cleanable），行显示验证单元数、可回收字节、共享硬链接字节与原因列表。
  - 原因列表包含：已验证单元统计；各根目录保留的未归属内容（数量/字节/示例名）；受保护内容；未通过内部校验的增量对象；以及原"无法整体清理"原因的本地化文案（解释为什么不能整组清理）。
- Rust 页面：
  - 行标题本地化显示"已验证构建产物 · N 个构建单元"；Tag = "已验证的构建单元产物" + 重建提示 (+ 过期时"满足保留期")；展开详情保留路径/Profile/文件数/mtime/大小/可回收字节。
  - 模式：轻量 = 仅增量；标准 = `defaultSelected`（含过期单元行，与 R2.1 相同规则 `keep_days>0 && newest<=cutoff`）；完整 = 所有 cleanable 行（增量 + 整组 bundle 或单元 asset，或二者混合的跨 Profile）；自定义 = 手动勾选任意 cleanable 行/资产。
  - 项目检查器资产列表显示 `Rust verified build units`（`formatAssetKindLabel`）并可勾选同一 candidate id；预算/选择由同一 store 管理。
- 后端 `ScanSnapshot.assets` 中新增 `AssetView { unitCount, residualUnknownBytes, residualProtectedBytes }`（后端-only 的 `units`/`unit_roots` 不跨 IPC，不写入 SQLite 快照）。

## 计划与执行
- `plan.rs`：`revalidate_asset_for_plan` 对 `rust_build_artifacts` 执行 `rust_profile_asset_prechecks` + `revalidate_unit_artifact_candidate`（返回裁剪后的候选，只保留计划内仍完整验证的单元）；`create_plan` 以裁剪后候选入计划并按其 `reclaimable_bytes` 统计。`COVERED_BY_PARENT` 逻辑对空 `targets` 资产不误判。
- `execute.rs`：`execute_unit_asset` 逐根调用 `tree::delete_selected_entries`，汇总 freed/shared/deleted/remaining；失败/取消返回 Skipped/Blocked/PartiallyCompleted/Cancelled，不自动重试；原因码复用既有映射（`DIR_CHANGED`/`PERMISSION_DENIED`/`FAILED`/`CANCELLED`）。
- `manager.rs`：`has_rust_items` 与 cargo 版本验证覆盖新 kind；执行前 `cargo_version_verified` 同样校验单元资产的 `cargo_version`。
- `tree.rs`：新增 `delete_selected_entries`（仅删选中顶层条目；根目录保留；子树必须与快照完全一致；TOCTOU 每项复核；空目录检查后 rmdir；未选中文件不动）。

## 已覆盖场景（真实隔离测试 `tests/r22_unit_cleanup_test.rs`，8 项全绿）
1. 多成员 workspace（2 lib/bin/test/build.rs）混合未知/受保护/伪造哈希文件 → 单元清理成功、未知文件逐字节保留、重建+测试+运行+二次构建成功。
2. cdylib/staticlib active CGU 多信号证据（正控）+ 3 种负控（假内容同名、真实对象改名 cgu、crate 名无验证目标）→ 仅正控清理，重建+测试成功。
3. build.rs 相对目录内符号链接 → 随单元清理并可重建；越界符号链接 → 该构建目录与其耦合的 build-script 目录覆盖保护、重建成功。
4. 扫描后/计划后新增文件 → `DIR_CHANGED` 拒绝/跳过且零删除。
5. deps 外部符号链接、用户子目录、`.env` → 保留；外部目标文件不变。
6. 增量候选 + 单元联合清理（共享硬链接 inode）→ 全部完成、重建+测试、无残留 payload session。
7. 自定义 profile + 拆分 build-dir（`[build] target-dir/build-dir`）→ 单元清理、双 profile 重建成功。
8. 真实工具链 1.90/1.94/1.95/1.98（固定 rust-toolchain.toml、隔离 HOME/CARGO_HOME/RUSTUP_HOME）→ 每版本构建→清理→重建→测试→运行成功。

其他（R2.1 既有 92 项测试 + 本轮新增 8 项 + 5 个新单测全部通过）：`cargo test -p muxlayer-cleanup`。

## 覆盖对照（CodeLeveler，只读）
- 清理前（R2.1）：incremental 64.82 GiB + profile 0（被 cua 未哈希 + Swift symlink 阻止）。
- R2.2 模型：incremental 66.74 GiB（同次扫描）+ 单元 232.79 GiB = 约 299.5 GiB 估算可回收；保留 247 MiB 未归属 deps 内容 + 696 KiB 指纹目录 + 最终二进制 0.45 GiB + examples 0.94 GiB。
- MuxLayer `src-tauri`（本地产物，只读探针）：R2.1 incremental 24.47?（同次 23.25 GiB + bundle 0），R2.2：incremental 23.25 GiB + 单元可回收 15.14 GiB（共享 16.35 GiB 在同时清理增量 session 时释放），保留 1.98 GiB 其他 checkout 路径的历史 CGU、1.77 GiB 未哈希静态/动态库输出、最终二进制。
