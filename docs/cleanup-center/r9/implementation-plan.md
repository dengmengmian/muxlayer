# R9 实现计划（保留完整路线，本轮已执行子集）

审计依据：`docs/cleanup-center/r9-master-audit/25-issue-register.md`、`26-implementation-roadmap.md`、`27-acceptance-contract.md`。

| 顺序 | 工作项 | 本轮状态 | 下一步 |
|---|---|---|---|
| 1 | 测试环境隔离与基线恢复 | 完成（环境缺工具链用显式 skip） | CI 提供 1.90/1.94/1.95/1.98 与 pre-seeded corepack |
| 2 | Cargo 1.98 split build-dir | 完成 | 在 CI 多工具链矩阵补 1.94/1.95 实跑 |
| 3 | 高风险规则收紧（tracked node_modules、cleanable/reclaimable、build 分类） | 部分完成 | 继续统一 Accounting、跨模块去重 |
| 4 | Windows 编译基础 | 编译通过，能力未完成 | 实现 Win32 文件身份/AllocationSize/执行/隔离 |
| 5 | SQLite 索引 benchmark | 未执行 | 1e5/1e6/5e6 实测后定表结构 |
| 6 | FSEvents / USN 验证 | 未执行 | 先做竞争窗口与连续性 PoC |
| 7 | R9.1 原生枚举 + 单次 Inventory + 流式结果 | 未执行 | 先 macOS getattrlistbulk 工程化，再 Windows FileIdBothDirectoryInfo |
| 8 | R9.2 持久索引 + 增量 20 场景 | 未执行 | 依赖 5/6 |
| 9 | R9.3 统一 Accounting / APFS clone | 未执行 | clone id 检测、purge 预检、observed delta |
| 10 | R9.4 规则引擎与覆盖补齐 | 未执行 | 声明式 + 原生 validator，逐类夹具 |
| 11 | R9.5 安全执行/恢复（含 Windows） | 未执行 | 保留 Unix 安全链；实现 Windows handle-based |
| 12 | R9.6 应用发现/卸载/归属 | 未执行 | macOS 归属模型 + Windows Registry/MSI/AppX |
| 13 | R9.7 重复引擎缓存/并行/clone | 部分（硬链接已修） | 缓存键含 dev/ino/size/mtime/ctime/algo/version |
| 14 | R9.8 Desktop 统一协调器/分页 IPC | 未执行 | 替换前端五阶段串行与 300ms 轮询 |
| 15 | R9 Final 独立复审/真机验收/本地 main 集成 | 未执行 | 全部门禁通过后再集成 |
