# 17 增量 40 场景状态（I01–I40）

判定基于本仓库实际自动化测试（`crates/muxlayer-index/tests/incremental_test.rs`、`index_test.rs`、`watcher.rs` 单元测试、`src-tauri/tests/cleanup_r9_unified_test.rs`）。状态：PASS=索引层有直接自动化断言并与全量扫描逐项对账；PARTIAL=部分覆盖/模拟；FAIL=业务模块未实现增量传播；NOT_EXECUTED=无自动化或需真机。

| ID | 场景 | 状态 | 证据/说明 |
|---|---|---|---|
| I01 | 新增普通文件 | PASS | scenario_02 |
| I02 | 删除普通文件 | PASS | scenario_03 |
| I03 | 修改文件大小 | PASS | scenario_04 |
| I04 | 内容变化大小不变 | PASS | scenario_05（ctime） |
| I05 | 文件改名 | PARTIAL | 父目录 diff 机制覆盖，无单独命名测试（目录改名有 scenario_08） |
| I06 | 目录改名 | PASS | scenario_08、review_cross_parent_directory_move |
| I07 | 跨目录移动 | PASS | scenario_07/09（同卷） |
| I08 | 大目录整体移动 | PASS | scenario_08（200 子文件） |
| I09 | 删除后同名重建 | PASS | scenario_10、review_replaced_directory_and_file_dir_type_swaps |
| I10 | 目录变文件 | PASS | review_replaced_directory_and_file_dir_type_swaps |
| I11 | 文件变目录 | PASS | 同上 |
| I12 | 创建硬链接 | PASS | scenario_11 |
| I13 | 删除一个硬链接 | PASS | scenario_11 |
| I14 | 删除最后一个硬链接 | PARTIAL | scenario_11 覆盖链接数变化；最后链接单独断言未显式列出 |
| I15 | 创建 APFS clone | NOT_EXECUTED | 需 APFS clonefile 夹具的增量场景未新增（Accounting 克隆有 cleanup 测试） |
| I16 | 修改 clone | NOT_EXECUTED | 同上 |
| I17 | 创建符号链接指向外部 | PARTIAL | 全量索引记录 symlink 且不跟随；增量无单独断言 |
| I18 | 符号链接目标改变 | NOT_EXECUTED | 未自动化 |
| I19 | 权限变化 | PASS | scenario_16 |
| I20 | 文件在扫描中变化 | PARTIAL | scenario_14 事件回放模拟；未做毫秒级并发注入 |
| I21 | 用户新增排除规则 | PARTIAL | fingerprint 变化 → 新全量构建 + prune_stale_scopes；有排除构建/增量测试，但“已存在索引后新增排除”未单独端到端断言 |
| I22 | 用户移除排除规则 | PARTIAL | 机制同 I21（新 fingerprint 全量补扫），无单独端到端断言 |
| I23 | 事件大量合并 | PASS | `watcher::tests::event_queue_coalesces_and_folds_parents` |
| I24 | 事件队列溢出 | PASS | `event_queue_overflow_marks_lost_continuity` |
| I25 | watcher 启动失败 | PASS（模拟） | `watcher_unavailable_forces_full_recalibration_instead_of_reusing_index` 注入 `watch_available=false`；未在真实 FSEvents 启动失败环境复验 |
| I26 | watcher 运行中断 | NOT_EXECUTED | 未注入运行中断 |
| I27 | 进程退出期间发生变化 | PARTIAL | 游标持久化与 since 重放机制沿用 Batch A；无跨进程重启增量断言 |
| I28 | 游标丢失 | PASS | scenario_20 |
| I29 | 游标回退或失效 | PASS | scenario_20、`usn_cursor_continuity_states` |
| I30 | 卷身份改变 | PASS | scenario_17 |
| I31 | 索引构建中断 | PASS | scenario_13、`cancellation_rolls_back_and_keeps_previous_snapshot`、`dropping_writer_without_commit...` |
| I32 | 增量更新中取消 | PARTIAL | 取消回滚覆盖写入阶段；独立“增量中途取消”未单独测试 |
| I33 | 索引构建期间用户再次扫描 | PARTIAL | 单飞与 cancel-then-rescan 逻辑已实现；无自动化并发测试 |
| I34 | 索引发布期间前端查询 | PARTIAL | `wal_reader_sees_previous_snapshot_while_writer_uncommitted`；staging 切换瞬态未并发压测 |
| I35 | 新增项目 Manifest | FAIL | 索引有新条目；dev 模块未按增量局部更新（有变化即重扫） |
| I36 | Workspace 成员改变 | FAIL | 同 I35 |
| I37 | Git tracked 状态改变 | FAIL | 同 I35（执行前保护复核不受影响） |
| I38 | 智能清理候选消失 | FAIL | smart 模块未消费变化集合，重扫后自然一致 |
| I39 | 重复文件内容变化 | FAIL | dupes 重扫后一致，无增量失效/局部重算 |
| I40 | 连续多轮变化后最终收敛 | PARTIAL | scenario_12 批量变更 + 全量对账；多轮交错与模块级收敛未覆盖 |

汇总：PASS 20，PARTIAL 11，FAIL 5，NOT_EXECUTED 4（I15/I16/I18/I26）；业务模块增量（I35–I39）是本批次遗留的主要架构缺口。
