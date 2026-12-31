# 10 增量引擎与业务传播（Batch A.1）

## 已实现

- macOS FSEvents 真实事件 → `EventQueue`（去抖/折叠/溢出丢失）→ `DirtyDir` diff → 新 generation 原子提交（Batch A 既有，本批次保持）。
- 排除路径过滤：`dirty_from_batch` 过滤内部路径（app data/quarantine/index db）与 `ResolvedScope.exclusions`；增量 refresh 内部再次过滤（防父目录刷新重新引入排除子树）。
- watcher 不可用安全回退（R9-044）：`watch_available=false` 时同步放弃“无变化”判断，强制全量重建并上报 `watcherUnavailable`。
- Windows 事件源（R9-043）：`WindowsChangeWatcher`（ReadDirectoryChangesW 路径事件 + USN journal id/wrap 连续性）已写出并接入协调器 `cfg(windows)`；未在 Windows 编译/运行验证。
- 业务模块增量：
  - 无变化（incremental 且 entries_added/updated/removed=0、unreadable=0、模块缓存 scope/generation 匹配）→ 协调器跳过全部模块（`skipped`），直接完成。
  - 有变化 → 索引增量更新成功，但磁盘/大文件/重复/开发/智能模块仍各自重新运行（未按变化集合局部刷新）。

## 未完成（如实）

- 变化集合（Created/Removed/Modified/Renamed/…）尚未建立统一模型并分发给各业务模块；模块视图未消费增量变化。
- 40 个增量场景的自动化覆盖现状见 `17-incremental-40-cases.md`（现有 24 个索引级场景通过，业务模块级、watcher 失败注入、Windows USN/Notify 场景未自动化/未运行）。
- 游标与 generation 的原子一致性沿用 Batch A 处理（cursor 与 generation 同事务提交）。
- 扫描期间文件变化（I20）在索引走查中未做全局二次校准，仍依赖扫描期间事件回放（macOS）或下一次同步比对。
