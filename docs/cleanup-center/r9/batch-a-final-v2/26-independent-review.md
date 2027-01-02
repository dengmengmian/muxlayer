# 独立复审记录

独立 Reviewer（未参与实现）先对完整未提交 diff 做只读审查，提出 2 P1 + 3 P2 + 2 P3 + 1 低置信边界；修复后第二轮只读复核确认无剩余 P0/P1/P2（仅 1 个 nlink 低信任边界保留）。

| ID | 级别 | 位置 | 问题/触发 | 根因 | 修复 | 回归 | 状态 |
|---|---|---|---|---|---|---|---|
| REV-01 | P1 | incremental.rs upsert/delete_orphan/delete_subtree | 单链接重命名/移动或 nlink 未知多路径时删除对象导致悬空 entry | rep 仅在更小名更新 + 回扫仅 nlink>1 | rep 指向刚观察条目；回扫覆盖 nlink_known==0||nlink>1 | incremental scenario_24；29 场景 PASS | FIXED |
| REV-02 | P1 | rules.rs smart_rules_for_path | 嵌套 temp 文件变化不失效 dir 规则；Saved State/Preferences/LaunchAgents/LaunchDaemons 不失效 leftovers | 路径依赖映射不完整 | 嵌套 temp 返回 files+dirs；新增 leftovers 目录映射 | smart_rule_cache_test 断言；PASS | FIXED |
| REV-03 | P2 | preview.rs top_files | Top-N 堆方向反，非递增大小序列丢大文件 | 误把 BinaryHeap max 当 min | Reverse<TopFile> + 正确替换 | 乱序 200 文件 top20 回归 PASS | FIXED |
| REV-04 | P2 | preview.rs top_key | 根 `/` 路径首字符被二次裁剪（sers） | 双重剥离分隔符 | 按 root=="/" 单独处理 | root_slash_top_key 回归 PASS | FIXED |
| REV-05 | P2 | smart_api/largej/dupesj/manager/global_candidates | 全局候选可包含非 completed/旧 generation/stale 或 refreshing 快照；Smart 文件硬链接共享未知未保守 | 访问器缺少状态/generation/stale 门 | 三访问器 completed+非 stale；current_snapshot 排除 refreshing/stale；Smart 文件 sharing_unknown=true | global_candidates 新保守会计单测 PASS | FIXED |
| REV-06 | P3 | incremental.rs delete_subtree | 删目录后父条目删除 SQL 子查询恒 NULL（no-op） | 删除顺序 | 预存 parent/name 且仅删 child_dir_id=root_dir_id | 替换目录测试 parity PASS | FIXED |
| REV-07 | P3/边界 | query.rs representative_entry/lookup_identity | nlink_known=false 或错误 nlink=1 时多 entry 只返回 rep/计 1 | 缺少无索引回扫 | 未修复（避免 Windows 全表扫描；仅影响展示/低信任 FS） | 记录于 issue register | OPEN/P3 |
| REV-08 | P3 | global_candidates.rs candidate_from_smart | Smart identity 固定 nlink=1 可能高估硬链接可释放 | ScanIdentity 缺 nlink | sharing_unknown=true 保守处理 | 新单测 unknown_bytes=4096/reclaim=0 | FIXED |

第二轮复核结论：四项修复均落在磁盘当前代码，未发现剩余 P0/P1/P2；残留仅 nlink 不准确文件系统低置信边界。独立复审未执行真实数据破坏性操作。
