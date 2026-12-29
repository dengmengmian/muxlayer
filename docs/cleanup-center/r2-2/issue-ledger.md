# R2.2 问题台账

| 问题 | 首轮发现 | 根因 | 实施修复 | 最终回归 |
|---|---|---|---|---|
| Profile 因未归属文件/符号链接/active CGU 整体阻塞 235 GiB | R2.1 已知 | 整目录 bundle 模型 | 新增构建单元级归属 + subset 删除器（02642fd） | r22_unit_cleanup 9 项 + 真实目录探针 |
| 真实快照 linked worktree ID 碰撞 3 组 | R2.1 snapshot4 复核 | id 仅 path 哈希 | raw_id(repository_id,path)（43cdc71） | r22_worktree 4 项 |
| 文案"6 个已集成含 unknown ignored"与逐项记录不符 | 本轮复核 | 汇总叙述错误 | 互斥状态+分区统计（43cdc71） | 同上 |
| Git 命令失败/超时后不核验实际状态 | 审计 C/本轮 | 只在成功时验证 | remove/prune 失败后均复核，区分 PartiallyCompleted/Completed/失败；prune exit0 静默失败也可识破（43cdc71） | r22_worktree git_remove/prune 测试 |
| build-script 单元半清理导致 build.rs 重跑失败 | 本轮新增测试发现 | 同包 build-script/run-build-script 耦合 | 越界/命中保护时整包耦合保留（02642fd/4c3bc37） | build_script_symlinks 测试 |
| 局部刷新把 scoped stats 当全量统计 | R2.1 已知低风险 | 字段复用 | refresh_stats/refresh_duration_ms 分离 + merge 抽 core + GlobalCaches 清零 + 状态视图一致（43cdc71/4c3bc37） | r22_refresh_stats |
| 独立审计：residual 漏算 rcgu_unverified/耦合 build 目录 | 独立审计 #2 | 统计路径遗漏 | 计入 residual + 预扫描耦合阻断（4c3bc37） | 核心回归 + 探针 residual 变化 |
| 独立审计：策略保护 fp 目录/单个产物不原子 | 独立审计 #4 | 逐 entry 判断 | fp 命中保护预筛 + 动态命中整 unit 转 protected residual（4c3bc37） | protecting_a_fingerprint_unit 测试 |
| 独立审计：#5 证据描述过度、#6 对象头校验弱、#7 失败提示、#8 零删 PartiallyCompleted、#9 死代码/拆分锁、#10 卷观测、#11 类型/回退、#12 lib-dSYM/dSYM 测试 | 独立审计 | 见独立审计表 | 4c3bc37 全部修复/补测 | 核心测试全绿；#3 性能优化（流式读/Arc 快照）未实施，列入限制 |
