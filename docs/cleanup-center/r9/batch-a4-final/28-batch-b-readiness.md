# Batch B 准入评估

## 结论：暂不具备进入 Batch B 的工程条件（READY_FOR_BATCH_B = NO）
本轮的明确方向是“先把 Batch A 生产闭环做扎实”。当前仍缺：
1. 真实清理空间业务口径（eligible/recommended/selected/estimated_reclaimable）与类别矩阵；
2. 三次独立扫描反向对账、稳定漏扫对象/字节、真实 Top100 与未分类空间解释；
3. Disk 完整树退役/按需加载、真实内存达标、B01–B12 消融与真实扫描关键路径优化；
4. Desktop D01–D55 与 Windows 原生验收、30 分钟最终长稳、独立复审；
5. 跨模块共享选择 UI、P21/P22/P24/P26/P27 与 C01–C10 完整矩阵。

## 已具备的输入
- 共享库存/索引与目录聚合、模块级/规则级/指纹级增量、全局候选模型与统一隔离计划管线。
- 本轮新增：Large 对象级增量、Cargo metadata/git ls-files 探针缓存、应用轻量发现/证据状态/可见行富化、结构化进程 trace、Cargo 夹具隔离。
- 真实 Release 基准显示子进程成本显著下降（HOME 206→114，内部盘 137→115），扫描时间小幅改善但未达标。
