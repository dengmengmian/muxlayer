# R7 已知限制与未完成项

## 1. 外部阻塞

- **macOS 锁屏**：2026-12-30 01:05 起本机进入需要密码的登录界面（`loginwindow` 前台）。最终候选 `2664811` 的 Debug/Release GUI 验收无法执行；所有依赖真实 WebKit/AX/窗口的最终验收（Scope/Memory/Perf/Real/R6/历史矩阵）均停在 BLOCKED/PARTIAL。未绕过登录认证、未修改系统安全设置。

## 2. 未完成验收（不虚称 PASS）

1. 最终候选 Debug 与 Release 的 R7-SCOPE / R7-MEMORY / R7-PERF / R7-REAL 重跑（pre-final Debug 已跑部分；最终构建已完成但未执行 GUI）。
2. R2.3 历史 36 场景完整重放；`s_r23.py` 仅覆盖子集且未在最终候选运行（原脚本仍指向旧数据目录名，未适配至新隔离 ID）。
3. R3 86 / R4 75 / R5 Disk 42 / Large 36 / Dupes 63 / R6 29 / CROSS 25 / SFTOOL 14 / Q 19 / REAL 20 / UI 17 / STAB 28 在最终候选 Debug+Release 全部重跑；旧 R5 脚本主要面向旧 root-picker 交互，未全部适配新统一 scope UI。
4. 完整故障注入矩阵（DB 初始/journal/最终写失败、锁竞争、只读、空间不足、目录/隔离区替换、重复恢复、崩溃恢复）与逐断言负控自动化。
5. 完整视觉矩阵：深色/浅色、中文/英文、小窗口/常用/最大化、键盘基线完整截图复核（pre-final 仅部分状态截图）。
6. Release R6-02 焦点恢复修复后的真实重跑（脚本已改轮询/焦点恢复，但未执行）。
7. 150k/500k/1M 规模与 PERF-10 大量重复文件；真实全盘重复文件默认 367.5s 未进一步优化或测量 hashBytes 总量。
8. 无 Full Disk Access 授权后的扩大扫描验证（未请求/未授予；普通权限降级已验证）。

## 3. 产品/数据限制

- 共享快照只记录 ≥256 KiB 文件；小于该阈值的文件不进入快照（大文件/重复文件请求低于下限阈值时返回 `SNAPSHOT_COVERAGE_INSUFFICIENT` 并诚实回退直扫），覆盖报告展示“快照记录 256 KB 以上文件”。
- `Unknown unattributed` 使用 `/System/Volumes/Data` used 减已归属占用，是近似口径（真实全盘实测 76.0 GB；并非精确账目）。
- 增量刷新只更新 `recorded_files/version/refreshed_at_ms/refreshed_at_ms`（并 bump generation 使派生视图 stale）；`files_total/dirs_total/total_*_bytes` 保持基准扫描口径直到下一次完整扫描（避免硬链接/小文件/包内目录口径漂移）；执行清理仍重新校验身份，不依赖缓存授权。
- 磁盘导航树上限 1,000,000 个目录/包/挂载叶节点；真实全盘 851k 目录已覆盖，但更大机器可能再次触发 `node_limit_truncated`（会诚实标部分结果并拒绝复用快照作为完整结果）。
- `app` 的路径大小/签名/probe 缓存按 bundle 目录 mtime+inode；若应用原地更新但不改 bundle 目录 mtime，缓存可能陈旧直到 TTL/重启（mdls 已加 5s TTL 且不缓存 None；其它缓存无 TTL）。进程内手动刷新可重探测，但非嵌套变更检测。
- 排除项对**已存在**路径做 canonicalize（解决 `/tmp` 别名与大小写）；若用户排除路径本身是符号链接，会解析到目标真实目录并排除该目标（比词法更严格，不漏排除）；不存在的排除文件采用词法路径。policy exclude 优先占用 100 项配额；用户 scope 最多 20 根 / 100 排除。
- `Refresh` 磁盘子树以 `|| false` 取消闭包运行（无独立刷新取消 UI）；刷新期间旧结果保持可查询，但会临时持有旧树+新克隆两棵树（子树刷新峰值可能上升），并以 `refreshing` 标志拒绝并发全量扫描；发布用 `scan_id+version` CAS。
- 快照派生 dupes 保留快照的已统计 totalAllocated/Logical（整盘口径），直接扫描路径显示重复组总字节；同一字段两种口径（UI 标签同为“已统计占用/逻辑大小”），已在文档披露。
- 全盘扫描多人/多卷环境未测试（仅当前单用户 Mac）；Windows/Linux 未实现/未测试；外接卷仅列出+可选择，未在真实外接卷执行扫描验收。

## 4. 正式发布边界（未阻止本地模块工程检查，但阻塞正式发布）

- 未签名 Developer ID、未公证、未配置 Updater 私钥（构建用 `createUpdaterArtifacts:false`）、未生成发布安装包、未替换 `/Applications/MuxLayer.app`、未 push/tag/release。
- 用户延期：30 分钟长稳测试 = `DEFERRED_BY_USER`，不阻塞本轮集成/闭包判定。
- 因上述未完成验收与锁屏阻塞，未合入本地 main；需解锁后继续完成最终候选 GUI 验收与历史矩阵，重新评估才能合入/关闭。
