# F2.6 真实清理空间业务数据

## 状态：NOT_MEASURED（未产出）
本轮没有在真实 HOME/内部盘扫描结果上计算并输出 `eligible/recommended/selected/estimated_reclaimable`、跨模块去重扣减、硬链接/Clone 扣减、类别矩阵与默认选择预计释放。原因是真实基准进程只打印了 Disk/Large/Dupes/Smart 模块结果摘要，未在该进程内调用 global candidate registry 进行只读汇总，且未新增可复用的真实数据汇总命令。

已获得的真实只读数字（仅物理/模块层，不得当作可清理空间）：
- HOME 首扫：磁盘逻辑/分配总计见 benchmark（`disk_allocated_bytes` 241,872,424,960；disk_files 2,387,567；large_found 32；dupes_groups 9；smart_items 377）。
- 内部盘首扫：`disk_allocated_bytes` 379,301,314,560；disk_files 3,308,414；large_found 67；dupes_groups 13；smart_items 381。
- 开发目录首扫：`disk_allocated_bytes` 130,163,638,272；disk_files 670,397；large_found 4；dupes_groups 4；smart_items 0。

## 提醒
上述数字是模块输出/物理统计，**不是**满足清理条件或预计释放空间；按任务要求不得用零值伪装已完成计算。真实业务空间数据仍为 unknown。
