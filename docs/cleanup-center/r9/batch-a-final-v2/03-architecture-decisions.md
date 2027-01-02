# 架构决策（全局结论）

见 `research/12-architecture-decisions.md`。本轮最终落地与偏离：
- AD-01 保留现有 Inventory/SQLite 索引：已执行；未引入第三方扫描器。
- AD-02 流式预览：已落地 `muxlayer-index::preview` + Tauri `UnifiedStatus.provisional` + React `ProvisionalPreviewPanel`；修复 top_files 堆方向与根 `/` top_key 回归。
- AD-03 对象级增量：仅落地 ChangeSet→项目依赖闭包（12→1）、Smart 规则级路径映射、Dupes 持久指纹组级更新；目录 Disk 节点/大文件对象/Workspace/Asset 未实现（保留为缺口）。
- AD-04 目录聚合/按需：`index_directory_aggregates` 持久化 + query 分页/按需读取；Disk 派生仍完整构建快照。
- AD-05 紧凑索引 v5：落地；实测 145.50 MiB/百万、5M 32.29s、396.5MiB RSS。
- AD-06 指纹缓存：落地并加 ctime/身份替换/算法版本失效测试；执行前全量复核保留。
- AD-07 全局候选：生产 adapter + IPC + 保守会计单测；UI 动态选择/统一计划未贯通。
- AD-08 事件模型：保留 FSEvents 提示 + 索引对照/保守全量回退；未引入 Watchman。
- AD-09 Desktop：锁屏不可绕过；隔离 bundle 构建/进程启动完成，D01–D40 BLOCKED；真实 WebView 自动化未实现。
- AD-10 Windows：cleanup 交叉 PASS；index/Tauri 受 MSVC SDK/离线依赖 BLOCKED；原生运行未执行。
