# F4.6 物理释放 P01–P30

## 已有验证（本轮回归通过）
- `crates/muxlayer-cleanup/tests/r9_physical_release_matrix_test.rs`：5 个测试通过（隔离临时目录，真实 APFS 操作）。覆盖：
  - P01–P03 普通文件/嵌套目录/空目录 quarantine→restore→purge；
  - P04 稀疏文件按分配块；
  - P05–P08 同目录/跨目录/外部硬链接引用计数与最后引用释放；
  - P09–P11 APFS Clone 保守计费（不重复计入）；
  - P12 符号链接不捕获；P13–P16 同卷移动/恢复/父目录子项重叠；P17/P18 跨 scope 同一物理对象；P19 权限拒绝；P20 身份变化拒绝对齐。
- `cleanup_r9_global_plan_test`（2 passed）本轮隔离夹具验证：
  - 全局选择（Large+Dupes+Smart）→ 统一计划 → 隔离 → 原路径消失 → 隔离列表 → 恢复 → 历史；
  - P17/P23 同物理对象跨模块合并为单计划项；
  - P28 计划后新增保护跳过并保留文件；
  - P29/P30 计划后文件变化导致单项失败、另一项隔离、恢复成功（部分覆盖）。
- 模型级：`candidates::tests::parent_directory_containing_duplicate_keep_is_blocked_for_global_selection`（P25 模型级）。

## 未完成
- P21（Developer 与 Large 同一文件真实物理实验）、P22（Smart 与 Developer 同一目录）、P24（三模块以上同对象真实选择）、P26（跨 scope 硬链接真实隔离恢复）、P27（创建计划后新增外部硬链接）、P25（父目录含保留副本真实文件系统执行链路）本轮未新增真实实验；P29/P30 仅部分覆盖。
- 未生成 P01–P30 完整矩阵计数；不得声称全部完成。
