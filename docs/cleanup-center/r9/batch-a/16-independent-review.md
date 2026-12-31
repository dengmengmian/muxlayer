# 16 独立复审记录

复审方式：独立子代理（未参与本轮实现）对 `c2cbcbc..c4146d9` 及后续工作区改动做代码级复审，重点为正确性/数据安全/SQLite/增量/coordinator/前端/Windows 代码；不修改文件、不运行重型构建。属于本会话内独立 Agent 复审，不等同于第三方人工评审（门禁 A42 = PARTIAL）。

## 发现与处理

| # | 严重度 | 问题 | 处理 |
|---|---|---|---|
| 1 | 高 | `index_directories` 唯一索引缺 `scope_fingerprint`，多 scope/根同名/改范围会冲突且旧 scope 永久残留重复汇总 | 已修：唯一索引改为 `(scope_fingerprint,parent_id,name)`；新增 `delete_scope_data`；同步后按同根清理旧 scope 与旧 watcher；新增双 scope 同根名测试 |
| 2 | 高 | 增量替换文件时旧 file object 成孤儿；file↔dir 类型切换留下 stale 子树/孤儿 | 已修：先更新 entry 再清孤儿；类型切换/替换时清理旧对象或延迟删除旧子树；`flush_pending_dir_deletions`；新增类型切换与孤儿测试 |
| 3 | 高 | bulk 枚举中途取消未置 `stats.cancelled`，增量可能把部分枚举当完整目录删条目并提交 | 已修：macOS/Windows 枚举后检查取消置位；refresh/apply 提交前再检查取消并回滚 |
| 4 | 中高 | 同名目录新 inode 重建时复用旧 id 且不重扫子树 | 已修：identity 不一致时删除旧子树并新建；新发现/替换目录递归刷新 |
| 5 | 中高 | 跨父目录移动同批刷新时旧父先删子树可能误删 | 已修：目录删除延迟到全部 target 刷新后，校验 parent/其他引用再删；新增跨父移动测试 |
| 6 | 中 | 索引 Accounting 克隆/硬链接叠加可重复计入；单成员克隆组被 HAVING 过滤导致 shared/estimated 缺失 | 已修：硬链接可回收查询排除全克隆共享对象；克隆组去掉 HAVING，单成员组也计 shared 且标 estimated |
| 7 | 中 | `UnifiedAccountingSink` 匿名对象 `anonymous_allocated_known` 恒为 false，丢弃已分配字节 | 已修：首条初始化 + 合并组合语义；匿名已知分配计入 allocated/reclaimable（link 未知则仅标 estimated） |
| 8 | 中 | 首次 FSEvents 基线 event id 未用于 cursor，重启后停机期间变更漏重放 | 已修：`latest_cursor` 取 latest 与 baseline 最大；首次全量后持久化 baseline cursor |
| 9 | 中 | `drain()` 不清 `lost_reason`，一次丢失后永远全量重建 | 已修：`take()` 一次性消费 |
| 10 | 中 | target 去重丢失 `recursive` 标志 | 已修：按路径合并 `recursive |=` |
| 11 | 中 | 增量祖先传播未传播 shared/unknown | 已修：Totals 增加 shared/unknown 并传播 |
| 12 | 中 | 目录聚合 `dir_count` 重复计数直接子目录 | 已修：writer 与 incremental 均去掉多余 `+1` |
| 13 | 中 | Windows nlink 未知被全部计 unknown 且 reclaimable 恒 0 | 部分修：不再把全部已分配字节塞入 unknown/shared（仅标 estimated、保守不计 reclaimable）；批量 nlink 获取仍待 Windows 侧设计/验证（文档明示） |
| 14 | 中 | USN V3 字段偏移按 V2 读取 | 已修：V3 128-bit 引用与 Usn/TimeStamp/Reason/Attributes/FileName 正确偏移使用 `read_unaligned` |
| 15 | 中 | `ReadDirectoryChangesW` 句柄缺 `FILE_FLAG_OVERLAPPED` | 已修 |
| 16 | 中低 | 并行 `ProjectSizeSink` 跨 worker 硬链接重复计数 | 已修：硬链接按 identity 入 map 合并后 finalize |
| 17 | 中低 | 监控线程把未处理的新事件 id 写入 cursor 可能漏事件 | 已修：cursor 仅用已 drain 批次游标 |
| 18 | 中低 | 全量后 lost 但事件全被自我排除时丢失 lost；`mark_lost` 无时间戳队列永不 ready；容量判断在折叠前误报丢失 | 已修 |
| 19 | 中低 | polled walk 未传 dir_seen（取消路径仍可能重复下钻 firmlink） | 已修 |
| 20 | 低 | index_projects 在目录删除后才删而失效 | 已修：调整删除顺序 |
| 21 | 低 | 前端取消竞态：后端已完成仍显示 cancelled 且不刷新 | 已修：以后端 state 为准，完成则正常刷新 |
| 22 | 低 | 非 Unix 回退 `nlink=1` 被标为 known | 已修：非 Unix `nlink_known=false` |
| 23 | 低 | `BuildReport.elapsed_ms` 只含 finish 计时；进度剩余 <256 未补 flush | 未修（低影响；顶层 sync outcome 时间正确） |

## 复审后复验

- `muxlayer-index`：38 passed（4 单元 + 24 增量场景/回归 + 10 索引测试）。
- `muxlayer-cleanup` lib 59 passed；`r9_accounting_test` 4 passed；`scan_rust_test` 7 passed。
- Tauri `cleanup_r9_unified_test` 2 passed。
- 上述修复后重新执行 100k/1M/5M SQLite 基准并更新 `06-sqlite-benchmarks.md`。
- 仍未解决/未验证项保留在 `17-final-gates.md`（Windows 运行时、真实 Desktop、模块统一复用、性能硬目标等），未用复审通过掩盖。
