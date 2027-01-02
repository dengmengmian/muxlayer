# 问题与风险登记（A4 Final 当前状态）

| ID | 级别 | 问题 | 现状/证据 | 下一步 |
|---|---|---|---|---|
| A4F-01 | P1 | Disk 完整内存树未退役，按需分页/根摘要查询未接入生产 | `derive_inventory_views` 仍构建完整 DiskScanSnapshot；内部盘 derive 4.27s，RSS 峰值 1145MiB | 建 schema v7 类别聚合或等价方案，迁移 Disk 页面到索引查询与节点增量 |
| A4F-02 | P1 | 真实扫描性能未达标 | 开发 17.46s>15；HOME 56.91s/索引 41.11s>45/35；内部盘 87.63s/索引 67.93s>60/45 | B01–B12 消融、索引写入/枚举瓶颈优化 |
| A4F-03 | P1 | 真实内存未达标 | 峰值 dev 327MiB、HOME 748MiB、内部盘 1145MiB；自然复扫内部盘 1490MiB | heap profile + 生命周期/快照释放 + Disk/Shared 退役 |
| A4F-04 | P1 | 真实清理空间业务数字未产出 | eligible/recommended/selected/reclaimable 全部 unknown；仅物理/模块统计 | 生产只读汇总真实扫描结果并输出类别矩阵 |
| A4F-05 | P1 | 跨模块共享选择 UI 未贯通 | 仅 store 计划路由统一到 globalPlanCreate；页面勾选不跨页同步、无统一底栏/查看已选；Dev 仍 legacy | 抽象 shared selection store + 统一底栏 + 替换地址/父项覆盖规则 |
| A4F-06 | P1 | 三次独立扫描对账/Top100/未分类缺口未做 | STABLE_MISSING unknown；多根未分类 unknown；十类 Top100 未生成 | 实现独立参考 A/B 对账并分类差异字节 |
| A4F-07 | P1 | B01–B12 消融与真实 heap profile 未执行 | 仅有协调器阶段耗时与 RSS | 建同数据集消融与 heap 采样 |
| A4F-08 | P1 | 30 分钟长稳/独立复审未执行 | 仅短回归；无独立 Reviewer | 最终候选上执行长稳与独立 review 闭环 |
| A4F-09 | P1 | Desktop D01–D55 未执行 | 会话锁屏 `CGSSessionScreenIsLocked=Yes` | 解锁环境执行隔离验收应用自动化 |
| A4F-10 | P1 | Windows index/Tauri/原生运行阻塞 | cleanup cross-check PASS；index 缺 MSVC SDK stdlib.h；无 Windows 真机 | 在 Windows/MSVC 环境编译并执行验收包 |
| A4F-11 | P2 | 自然复扫内部盘仍有 52 子进程、24.6s | 6 cargo metadata + 34 git_worktree + 生态 probes；changeset 影响 dev | git worktree 状态缓存、仓库粒度合并、逐项目失效 trace |
| A4F-12 | P2 | Large 增量回退条件较多 | 目录/硬链接/占位/截断均回退全量；只覆盖简单文件级 | 扩展对象级目录/硬链接模型 |
| A4F-13 | P2 | Developer 完整依赖图/Workspace/Repository/Asset 级增量未完成 | 已有项目闭包 + metadata/git 缓存；资产/工作树无独立依赖对象 | 建立仓库/工作树/资产对象依赖图与 revision |
| A4F-14 | P2 | C01–C10 全阶段矩阵与 P21/P22/P24/P26/P27 实机实验未补齐 | 既有局部故障注入与 P01–P20/P17/P23/P25(模型)/P28/P29/P30(部分)通过 | 补全真实隔离实验与 1M/5M 全阶段崩溃注入 |
| A4F-15 | P2 | 前端可见行富化与统一计划路由缺组件测试 | tsc + 45 cleanup vitest 通过；新增 UI 逻辑未逐项交互测 | 增加 AppsPage/store/模块计划路由组件测试 |
| A4F-16 | P2 | Flaky 专项未完成 20 次压测 | rust_profile 环境根因已修；a3_incremental 事件竞态已修；r21 未复现 | 连续 20 次定向/并行/高负载运行 |
| A4F-17 | P3 | Clippy 历史告警未清零 | 本轮 touched 文件新增告警清零；历史 99 条未全量治理 | 按 crate/lint 分类清理 |
| A4F-18 | P3 | 进程 Record 仅有界内存队列，未持久化逐项目 trace | 匿名 id/reason 可观测；无输入 revision/changed_dependencies 字段 | 落盘诊断 trace 或结构化指标导出 |

计数：OPEN_P0=0；OPEN_P1=10（A4F-01..10）；OPEN_P2=6（A4F-11..16）；OPEN_P3=2（A4F-17..18）。
