# 10 空间计量与释放实验（Batch A）

## 已验证

1. **硬链接**：`hardlinks_are_counted_once_and_symlinks_are_zero`、`external_hardlink_is_shared_and_not_reclaimable`、`hardlink_tree_delete_distinguishes_internal_and_external_links`。外部链接共享字节不计可回收；树内全部链接删除才计入；删除后幸存对象元数据（nlink/ctime）通过原生枚举刷新（`scenario_11_hardlink_add_remove`）。
2. **APFS Clone 检测（真实 clonefile）**：`inventory::tests::bulk_detects_apfs_clone_metadata` 与 `accounting::tests::unified_accounting_dedupes_hardlinks_and_clones` 验证 `clone_id`、`refcount`、`EF_SHARES_ALL_BLOCKS`、同组去重、`clone_aliases`。
3. **APFS Clone 释放高估修复（R9-010/R9-024）**：
   - `fileops_unix::purge_quarantined` / `delete_confirmed_file` 对克隆共享文件返回 `freed_bytes = 0`，计入 shared；`delete_confirmed_tree` 使用 `walk_accounting` 估算 = 物理去重后且在树外无引用时才计入。
   - `r9_accounting_test::apfs_clone_purge_reports_zero_freed_until_last_reference`：克隆一份隔离后清空报告 freed=0、原文件保持可读、实测卷可用空间变化 <2MiB（4MiB 克隆无释放）。
   - `clone_tree_delete_is_conservative_when_external_reference_remains`：树外持有克隆时释放 0；树内成对克隆物理只计一次。
   - 已知边界：APFS 删除最后一个克隆引用后仍保留 `SHARES_ALL_BLOCKS/refcnt=2` 元数据（实测），因此保守报告 0，真实释放由 `observed_free_space_delta_bytes`（执行前后 `statvfs`）呈现。
4. **稀疏文件**：`sparse_file_purge_reports_zero_allocated_release`（16 MiB 逻辑稀疏文件不报告逻辑大小释放）。
5. **真实 HOME 统一计量**（`muxlayer-index-real /Users/mengmian`，只读）：2,441,174 目录项、2,358,306 唯一文件对象、82,868 硬链接去重、18,513 克隆别名；logical 282.6 GB、物理估算 allocated 218.1 GB、shared 25.5 GB、unknown 9.8 GB（部分共享克隆无法精确量化）、estimated reclaimable 198.4 GB、confidence=estimated。

## 尚未完成

- 统一 Accounting 的 `eligible/recommended` 业务填充与跨模块候选去重尚未全部切入现有 large/dupes/smart/app 规则（Batch B/D）。
- `cleanable=false` 已有归零测试保护，但“不根据目录名判定构建产物 / `buildBytes` 口径”仅在 `scan.rs` 的 `ProjectSize` 局部修正；未全部迁移到新 Accounting。
- 14.6 的 15 项隔离释放实验尚未扩成全自动矩阵；已实跑：普通文件、硬链接（内部/外部）、APFS Clone（外部/内部/最后克隆）、稀疏文件、隔离区 move/restore/purge（既有 R3 测试 + 新增 R9 测试）；未实跑：部分失败/取消下的卷 delta 对比、父子目录重复候选、跨模块同对象、跨卷。
- 未在当前会话运行真实“清理前/后系统 `df`”对照矩阵（只读 HOME 扫描 + 隔离夹具释放）。
