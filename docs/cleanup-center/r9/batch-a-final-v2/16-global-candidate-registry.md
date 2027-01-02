# 全局候选注册表（A3.5）

- 生产 adapter：`src-tauri/src/cleanup/global_candidates.rs` 将 Smart/Large/Dupes/Developer 已完成且非 stale 结果映射为 `CleanupCandidate`，按规范化路径合并，按物理对象（dev/ino/clone 组）计费；keep/保护/父目录/子项阻断；Smart 文件因无 nlink/clone 信息标记 `sharing_unknown=true`（未知共享，不报独占可释放）。
- IPC：`cleanup_global_candidates_view(selected_ids_json)` 与 `cleanup_global_selection_set(selected_ids_json)` 已注册绑定；`shared.global_selection` 保存选择；单元测试 4 个：跨模块同路径合并、keep+父目录阻断、外部硬链接共享、Smart 文件保守未知。
- 核心模型 `candidates.rs` 单测覆盖同路径合并、保护/风险取保守、clone 组/硬链接、未知共享、别名、跨 scope 去重。
- 未完成：React UI 动态全局选择未接入；全局候选未成为 fileplans/执行/隔离恢复唯一来源；P21–P30 未真实执行；真实全局 eligible/recommended/selected 值 unknown → GLOBAL_CANDIDATE_INTEGRATION/SELECTION/CROSS_MODULE_DEDUPLICATION=PARTIAL。
