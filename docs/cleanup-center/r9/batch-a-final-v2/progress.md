# Batch A Final v2 — Progress Ledger（最终）

- Branch `cleanup-engine-r9`; initial HEAD `6a27ffe`; production/test code candidate `fe54aad` (tree `624085c`); main `4aa588c` untouched.
- Run ID `r9a3-v2-final-20270102`; isolated root `/private/tmp/muxlayer-r9-a3-r9a3-20270102-133547/`.
- 完成：A3.0 10 仓库研究/许可/架构/基线；A3.1 流式预览后端+前端+回归；A3.2 项目/规则/指纹增量；A3.3 v5 索引/批量写入/hint 会计/1M/5M 硬指标/崩溃矩阵/损坏恢复；A3.4 持久指纹缓存；A3.5 后端全局候选适配+IPC+只读覆盖/Top100/参考对账；A3.6 隔离 Desktop 构建/启动、Windows cleanup 交叉、30min soak（结果见 evidence/soak.json）；独立复审 2 P1/3 P2/2 P3 修复并复核无剩余 P0/P1/P2；文档/证据/本地提交。
- 未完成/阻塞：对象级 Directory/Large/Workspace/Asset 增量；全局选择→统一计划执行与 P21–P30；真实性能/内存目标（dev/HOME/internal）；真实 reverse 残余；Desktop D01–D40 锁屏 BLOCKED；Windows index/Tauri/原生 BLOCKED；多轮冷缓存/heap 归因（详见 27-issue-register.md）。
- 最终验证：cleanup 251 passed；index 77 passed；Tauri lib 2253 passed/5 ignored + 4 new global candidate tests；Tauri cleanup integration 36 passed；frontend tsc/vitest 1145/vite build PASS；clippy cleanup+index Tauri exit 0；storage 100k/1M/5M PASS；crash matrix 1M/5M 5 阶段 PASS；soak PASS；git diff --check PASS。
