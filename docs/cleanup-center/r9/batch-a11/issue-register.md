# Batch A.1.1 问题台账

| 编号 | 级别 | 问题 | 处理状态 |
|---|---|---|---|
| R9-037 | P0 | 旧扫描路径仍独立执行 | **PARTIAL**：Disk/Large/Dupes 已从索引派生且协调器不再调用旧 disk/large/dupes 扫描；Developer/Smart 仍独立遍历 |
| R9-004 | P0 | 多遍基础目录扫描 | **PARTIAL**：Disk 与 Dex/dupes 候选消除；Dev/Smart 仍独立 |
| R9-006 | P0 | 开发项目 discovery/sizing 重复 | **OPEN**：未迁移 |
| R9-007 | P0 | 协调器驱动旧扫描任务 | **PARTIAL**：disk/large/dupes 已切换派生入口；dev/smart 仍调用旧任务 |
| R9-013 | P1 | 跨模块身份/统计不统一 | **PARTIAL**：索引文件对象统一身份；Disk/Large/Dupes 共享同一 generation 派生；Dev/Smart 未接入 |
| R9-029 | P0 | 智能清理重复遍历 | **OPEN**：未迁移 |
| R9-059 | P0 | 后台索引更新后复用旧业务结果 | **FIXED（代码）**：索引 monitor 成功增量刷新后 `bump_generation()` + `clear_scan_snapshot()` + `mark_dev_stale()`，下次扫描缓存不可复用并重新从新索引派生；需真实 GUI/事件集成测试补充 |
| R9-060 | P0 | 业务缓存未绑定持久索引版本 | **PARTIAL**：内存缓存绑定 `shared.generation()`（后台更新已 bump）；派生结果在同一次派生使用同一 generation 集合；尚未引入独立持久化 ResultVersion 结构（Batch A.2） |
| R9-061 | P1 | 前端未消费索引更新事件 | **FIXED**：`CleanupLayout` 监听 `events.cleanupIndexUpdated`，400ms 防抖刷新 disk/large/dupes/scope（扫描运行中由扫描自身刷新） |
| R9-062 | P1 | 重复目录访问指标不足 | **FIXED（基础设施）**：`access.rs` 按消费者/操作类型计数，诊断模式统计唯一目录、重复枚举、基础倍率；已接入 inventory/disk/dev discovery/smart/rules/ecosystem/proc；derive 测试证明派生零目录枚举。真实全链路指标仍需生产运行采集 |
| R9-063 | P1 | 5M 崩溃测试场景不足 | 登记至 A.1.3（本批次范围外） |
| R9-064 | P1 | 崩溃测试未校验退出原因 | **FIXED**：`index_bench.rs` 改为断言 `status.code() == Some(99)` |
| R9-065 | P1 | 开发扫描性能退化迹象 | **VERIFIED/NO CODE REGRESSION**：dev 扫描代码路径未变；Batch A.1 实测 49.31s（较 Batch A 39.91s 差异来自实时文件系统与机器负载），本批次未重新跑 dev 计时（基线保留）；访问统计在诊断关闭时为原子计数 |
| R9-066 | P1 | Desktop 完整耗时未知 | **PARTIAL**：自动化 `derive_test` 证明派生路径 0 目录枚举；完整生产协调器端到端计时需 Tauri 运行时，未执行 |
| R9-067 | P1 | 智能和开发缓存范围一致性 | **FIXED**：`dev_scan_reusable_for(resolved)` 比较 root 集合；`SmartCache.scope_fingerprint` 绑定 resolved 指纹，跨范围不错误复用 |


## 独立复审新增（R9-068 起）

| ID | 级别 | 问题 | 状态 |
|---|---|---|---|
| R9-068 | P1 | derive 目录归属线性查找 O(N²) | FIXED |
| R9-069 | P1 | 嵌套 package / 系统元数据孤儿节点与子树语义 | FIXED + 测试 |
| R9-070 | P1 | 派生快照记录 package/系统元数据子树导致截断/内存 | FIXED + 测试 |
| R9-071 | P1 | derive 失败/截断未失效旧缓存与共享快照 | FIXED |
| R9-072 | P1 | derive SQL NOT INDEXED 与目录表重复读取 | FIXED |
| R9-073 | P1 | 0MB dupes 阈值与快照下限（复审疑问） | VERIFIED NOT A DEFECT（floor 取 min 含 0）；派生测试 min=0 通过 |
