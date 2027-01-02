# 架构决策记录（基于源码研究）

| 编号 | 议题 | 决策 | 依据与验证 |
|---|---|---|---|
| AD-01 | 是否替换 Inventory/扫描库 | 保留现有 native inventory + SQLite 索引；只借鉴 2drivescan/dua-cli 的流式/聚合思路 | 现有 128-bit 身份、exclusions、覆盖记录与安全链已通过测试；整库替换风险高 |
| AD-02 | 首批结果 | 在 FullScanWriter 上增加有界 `ProvisionalPreview`（top dirs/files/projects/cache 类别），经 150ms 节流进入 UnifiedStatus，仅运行态可见、不可计划/清理 | `preview_stream_test`、前端 `cleanupScan.test`；真实枚举流产生 |
| AD-03 | 对象级增量 | 采用显式 ChangeSet → 项目依赖闭包 + 规则路径依赖映射 + 输出复用；不引入 Salsa 运行时 | 13 项规则路径单测、项目增量集成测试（12 项目改 1 个，reanalyzed=1/reused=11） |
| AD-04 | 目录级增量 | 索引层目录聚合并存 `index_directory_aggregates`，查询按需走聚合与主键；Disk 快照仍从索引派生（完整对象补丁尚未实现，保留为缺口） | 索引增量更新聚合/祖先已由 incremental_test 覆盖；Disk 单文件局部补丁未证明安全 |
| AD-05 | 紧凑索引 | Schema v5：整数 scope_id、WITHOUT ROWID 条目/聚合表、meta 生成列打包标志、clone 侧表、代表条目指针、精简索引 | 100k/1M/5M 实测（见 13） |
| AD-06 | 重复文件指纹 | 独立实现 `ContentFingerprint` 持久缓存（dev/ino_hi/ino/size/mtime_ns/ctime_ms/algo）+ 局部分组更新；执行前仍全量复核 | `dupes_fingerprint_cache_test` 5 场景；DB 持久化测试 |
| AD-07 | 全局候选 | 生产适配器将 Smart/Large/Dupes/Developer 真实结果映射到 `CleanupCandidate`，按路径合并、按物理对象计费；keep/保护/父目录阻断 | global_candidates 单测；UI 动态统一选择仍为缺口 |
| AD-08 | 事件模型 | 保留 FSEvents 提示 + 对照刷新；新增 fresh/truncated 语义评估记录；不引入 Watchman | 现有 watcher/incremental 回归 |
| AD-09 | 桌面验收 | 屏幕锁定为外部阻塞，不绕过；真实进程/构建保留；隔离构建的 WebView 自动化未完成 | `CGSSessionScreenIsLocked=true` 证据 |
| AD-10 | Windows | 继续共享代码 + Windows 原生实现；无 MSVC/VM 时仅做交叉编译检查并如实标注 | 环境检查 |
