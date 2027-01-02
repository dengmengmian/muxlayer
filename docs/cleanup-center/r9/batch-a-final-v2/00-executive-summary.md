# Batch A Final v2 — 执行摘要

**结论：PARTIAL。** 本轮完成了 A3.0 源码研究、A3.1 流式 provisional 预览（后端+前端）、A3.2 项目/规则级增量、A3.3 紧凑 v5 索引与 1M/5M 硬指标、A3.4 持久重复指纹缓存、A3.5 后端全局候选适配与真实只读 coverage/反向对账、A3.6 隔离 Desktop 构建/启动、Windows cleanup 交叉编译、30 分钟 soak；独立复审 2 P1/3 P2/2 P3 已修复（第二轮确认无剩余 P0/P1/P2）。未闭合项包括对象级目录/大文件/Workspace/Asset 增量、全局选择→统一计划执行（P21–P30）、真实性能/内存目标、真实 Desktop D01–D40（锁屏 BLOCKED）、Windows index/Tauri/原生运行（缺 MSVC SDK/环境）、真实 reverse 残余未解释差值。不得宣称 Batch A 全部通过。

- 代码候选：`fe54aada0684763e7ef654ebb6719f38eb984ac3`（tree `624085cd853c04c0338fe68f1c1e44a402e4c0b8`）
- 关键实测：5M 索引 32.289s / 763,224,064B / 145.50MiB/百万 / 396.5MiB RSS；100k 444.8ms；1M 4,047.9ms；受控项目增量 12→1（609ms）；单文件索引增量 191ms；真实开发扫描 18.573s/首条2.871s/110 子进程；HOME 62.860s/首条2.698s/206 子进程；内部盘 91.157s/首条2.820s/137 子进程。
- 完整报告与 56 问回答见 `R9-BATCH-A-FINAL-V2-CONSOLIDATED.md`。
