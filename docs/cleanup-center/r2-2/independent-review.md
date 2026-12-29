# 独立审计（子 Agent，只读）
范围 `5a95190..43cdc71`（随后 4c3bc37 修复）。结论：**无阻断/高风险可误删未知/用户文件路径**；发现 中×4、低×8。
- 中 #1 局部刷新 GlobalCaches 沿用旧 refresh 统计 → 已修（finalize 清零、refresh 状态视图用 refresh_*）。
- 中 #2 residual 漏算未验证 CGU 与耦合 build 单元 → 已修（预扫描耦合保护 + 计入 residual unknown/protected）。
- 中 #3 大 target 重复读/快照克隆成本 → **未完全修**：保留整文件校验（上限 512 MiB）与 roots 克隆；列入限制与性能 PARTIAL。
- 中 #4 policy 非原子 → 已修（整 unit 原子保留 + 测试）。
- 低 #5 证据文案 → 已改为如实描述；#6 Dot/Legacy 对象头统一 relocatable 校验；#7 失败/超时提示与外部释放不计 freed；#8 零删除失败返回 Skipped + 失败 root 中止；#9 死代码/拆分锁 guard；#10 卷观测回退 unit_roots/path；#11 TS ScanTotals 字段 + 回退语义对齐；#12 lib-dSYM 归属与 dSYM 正反单测。
