# 物理释放矩阵 P01–P30

- P01–P20 真实隔离执行（`evidence/physical-release.json`，17 条观测，P13–P15 合并、P17 仅 model）：
  - P01 普通文件 1MiB roundtrip/purge freed；P02 目录 1,310,720B；P03 空目录 0；P04 稀疏逻辑16MiB分配0/释放0；P05 同目录硬链接 1MiB/删一 freed0/剩余1；P06 跨目录 2MiB/shared；P07 外部硬链接 reclaim0/外部完整；P08 最后硬链接 purge 1MiB；P09 clone 两文件 allocated4MiB/attributed8MiB/删一0；P10 部分修改 clone shared=8MiB/estimated/freed0；P11 最后 clone freed0 保守；P12 符号链接不跟随拒绝 capture；P13–15 隔离/恢复/清除 512KiB；P16 父子重叠计一次；P18 跨 scope 物理去重（combined 1.25MiB < attributed 2.25MiB）；P19 不可访问 unknown/error；P20 执行前身份变化拒绝触碰。
- **P17**（多模块同一候选）仅由 `candidates.rs` model 单测覆盖，未走真实跨模块计划（PARTIAL）。
- **P21–P30 未执行**（NOT_EXECUTED）：Developer+Large 同文件、Smart+Developer 同目录、Large+Dupes 同对象、三模块以上、父目录含重复 keep、跨 scope 硬链接、选择后外部硬链接、选择后保护变化、全局计划部分失败重规划、隔离恢复后选择/空间一致。模型语义部分由 candidates 单测覆盖；真实全局计划/隔离以外的统一选择未接线，不能标 PASS。
