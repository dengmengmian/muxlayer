# 构建单元归属模型与证据

实现：`crates/muxlayer-cleanup/src/rustunits.rs`；数据结构：`types.rs` 的 `UnitArtifactEntry` / `RustBuildUnit` 与 `AssetCandidate.{unit_roots,units,residual_*}`。

## 1. 数据模型
- `rust_build_artifacts` 资产（每个 profile 至多 1 个）：持有 3 类根目录快照（`deps`、`.fingerprint`、`build`，仅包含参与验证的目录；`.fingerprint` 始终参与以保留校验上下文）。
- `RustBuildUnit`：`id`（稳定哈希：profile 路径 + 单元目录或 CGU crate 名）、`hash`（指纹哈希；loose incremental 组为 None）、`label`（包名/crate 名）、`kinds`（lib/bin/test/example/build-script/run-build-script/output/incremental_object）、`evidence_level`（`FINGERPRINT_UNIT` / `OBJECT_CGU_MARKER`）、`entries`（精确 `{root, rel_path, kind, dev, ino, size, mtime_ns, nlink, blocks}`）、聚合 `allocated/reclaimable/shared/files/newest`。
- 一个物理文件只出现在一个单元的 `entries` 中；目录条目表示"整棵已校验子树随目录删除"，其所有后代条目均被验证。

## 2. 归属证据等级
| 对象 | 证据 | 处理 |
|---|---|---|
| `.fingerprint/<pkg>-<hash>/` | 目录名 `<pkg>-<16hex>`；子项仅允许 `invoked.timestamp` / `dep-*` / 已知 kind 标记与配对 `.json`；目标名解析；唯一哈希 | 验证通过的单元可清理自身 fp 目录 |
| deps 哈希产物 | 哈希+规范化目标名同时命中已验证 fp 单元；后缀 ∈ 白名单 | 可清理并归属单元 |
| deps `.dSYM` | 同上 + 子树仅 `Contents/Info.plist`、`Contents/Resources/DWARF/<stem>`、`Contents/Resources/Relocations/<arch>/*.yml`、无符号链接 | 可清理（整目录） |
| deps `.rcgu.o`（dot / legacy） | 哈希+目标名（legacy 还要求内部 crate 名一致）+ 有效目标文件头；dot 亦接受与已验证增量会话同 inode | 可清理并归属单元 |
| deps `.rcgu.o`（active，无哈希） | 见 `stale-cgu-analysis.md`：有效 relocatable 对象头 + 对象内含 `@/<cgu>` 且与文件名一致 + 含当前 workspace 根路径 + crate 为已验证目标 | 归入 `OBJECT_CGU_MARKER` 组 |
| `build/<pkg>-<hash>` | 哈希+包名命中 build-script/run-build-script fp 单元；内部仅 file/dir/symlink，符号链接必须相对且词法归一后留在本单元目录内 | 可清理（整目录），并与其 build-script 兄弟单元**耦合**：任一目录不可验证/命中保护则同包两个单元一并保留 |
| 未哈希输出（`cua_driver_sdk.*` 等） | 无哈希、无法定位具体单元 | 保留（residual，python/说明性原因） |
| 其他未知文件/目录/符号链接/特殊文件 | — | 保留（residual），不阻止其他独立单元 |

## 3. 否定规则（明确不作删除依据）
仅文件名、仅扩展名、仅位于 target/deps、仅哈希在 fp 但目标名不符、仅 nlink=1、仅"很久没变"、仅"不在当前增量会话"——均不单独授权。任何校验失败/异常 → 该条目留在原地并以原因计数展示。

## 4. 重验证与执行（复用 R1/R2.1 安全模型）
- 计划创建 / 执行前：`revalidate_asset_for_plan` → `rust_profile_asset_prechecks`（授权根、Cargo 版本+Pinned、metadata 目录、保护规则、构建锁快照）+ `revalidate_unit_artifact_candidate`：逐个根目录重新 `tree_snapshot` 并要求与扫描快照精确一致（任何新增/删除/修改/重命名 → `DIR_CHANGED` 跳过）；基于现场快照重新执行一次 `build_profile_units`（active CGU 内容重读），只保留计划内且仍完整验证的单元（范围只缩不扩）。
- 执行：`execute_unit_asset` 先获取构建锁（`.cargo-lock` + 拆分 build-dir 的目标锁），再对每个根调用 `tree::delete_selected_entries`：仅删除选中 top-level 条目；目录按计划快照子树递归删除（每项删除前 `statat` 复核 dev/ino/size/mtime/blocks；目录直接子项数必须等于快照、删后必须为空并复核 inode 再 `unlinkat(REMOVEDIR)`）；未选中文件永不触碰；任何变化/消失/新增 → 中止并回报 `DIR_CHANGED`（已删部分不恢复，部分完成如实统计）；取消每项检查；`freed/shared` 按删除时实时 nlink 统计。
- 锁生命周期与 R2.1 bundle 一致：检查/复核 → 加锁 → 删除 → 释放；构建锁被占用/被替换/缺失 → `BUILD_IN_PROGRESS`/`BUILD_STATE_UNKNOWN` 跳过。

## 5. 统计口径
- `allocated_bytes`：条目（含目录子树）文件/符号链接块之和；`reclaimable_bytes`：其中 `nlink<=1` 的文件块（保守；与 incremental 共享硬链接计入 shared）；`shared_hardlink_bytes`：`nlink>1` 文件块。多个选中对象共享 inode 时，只有最后一个 unlink 在实际执行中计为 freed（与 R2.1 一致）。
