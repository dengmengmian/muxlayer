# 09 增量刷新 20 场景（R9 Batch A）

所有场景位于 `crates/muxlayer-index/tests/incremental_test.rs`，每个场景在独立 TempDir 夹具中执行，并与“同一文件系统的全新完整索引”逐项对照（路径/类型/allocated/logical/nlink/identity/clone group/mtime/ctime + 目录聚合 + AccountingSummary）。

| # | 场景 | 测试 | 结果 | 说明 |
|---|---|---|---|---|
| 01 | 无变化重检 | `scenario_01_no_change_recheck` | PASS | 增量 generation 推进，条目计数 0，摘要复用，逐项对账一致 |
| 02 | 新增单文件 | `scenario_02_add_single_file` | PASS | 父目录刷新新增条目 |
| 03 | 删除单文件 | `scenario_03_delete_single_file` | PASS | 条目与孤儿对象移除 |
| 04 | 修改文件大小 | `scenario_04_modify_file_size` | PASS | 对象元数据与聚合更新 |
| 05 | 内容变化大小不变 | `scenario_05_content_change_same_size` | PASS | ctime 变化被持久化（不只依赖 mtime/size） |
| 06 | 修改 mtime 后恢复 | `scenario_06_restored_mtime` | PASS | 恢复原 mtime 仍通过 ctime 与完整对账一致 |
| 07 | 目录整体移动 | `scenario_07_directory_move` | PASS | 目录身份复用，子树不重写 |
| 08 | 大目录改名 | `scenario_08_large_directory_rename` | PASS | 目录 id 不变，仅更新目录行，200 子文件无需重写 |
| 09 | 跨边界移动 | `scenario_09_cross_boundary_move` | PASS（同卷模拟） | 移出 scope 删除、移入递归发现；**未在第二物理卷实跑** |
| 10 | 同名删除后重建 | `scenario_10_delete_and_recreate_same_name` | PASS | identity 变化，不复用旧记录 |
| 11 | 硬链接新增与删除 | `scenario_11_hardlink_add_remove` | PASS | nlink/共享字节/去重计数更新，幸存对象从原生枚举刷新 |
| 12 | 批量构建文件变化 | `scenario_12_bulk_changes` | PASS | 150 删除 + 130 新增，有界完成 |
| 13 | 索引写入中断 | `scenario_13_write_interrupted_rolls_back` | PASS | 取消/中断回滚，旧 generation 可见；`dropping_writer_without_commit_rolls_back_uncommitted_generation` 覆盖崩溃回滚 |
| 14 | 扫描期间变化 | `scenario_14_changes_during_scan` | PASS（事件回放模拟） | 扫描后 dirty 回放收敛；真实并发窗口在 FSEvents 初始扫描流程中实现，未逐毫秒注入 |
| 15 | 事件丢失/缓冲区溢出 | `scenario_15_event_loss_full_recalibration` | PASS | `events_lost` 触发完整重扫并标记 fallback reason |
| 16 | 权限变化 | `scenario_16_permission_change` | PASS（非特权用户，否则自动跳过） | 不可读目录不删除旧条目、不计入成功覆盖；恢复权限后增量消除差异 |
| 17 | 磁盘离线/重挂载 | `scenario_17_remount_identity_change` | PASS | volume id 与 root 身份变化触发完整重建 |
| 18 | 隔离区恢复 | `scenario_18_quarantine_restore` | PASS | 移出后增量删除，恢复后增量加入 |
| 19 | 外部程序恢复文件 | `scenario_19_external_restore` | PASS | 新 identity，重新建立对象 |
| 20 | 游标连续性无法证明 | `scenario_20_cursor_unproven_full_rescan` | PASS | 显式完整校准 |

真实 FSEvents 覆盖：`watcher::tests::fsevents_delivers_real_change_and_detects_removal`（真实文件创建/删除事件），`cleanup_r9_unified_test::filesystem_event_triggers_incremental_refresh`（Tauri shared 层 watcher → 增量同步 → 文件数变化）。
