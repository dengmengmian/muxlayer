# 独立参考扫描与反向对账

- 实现：`scripts/cleanup-engine-audit/a3_coverage_report.py`：读取只读 v5 SQLite，按 `index_directory_aggregates.direct_bytes` 分区；独立参考使用 `os.walk+lstat`，不跟随符号链接，停留根卷，记录权限错误；输出 Reference Only / MuxLayer Only / Same Identity Different Size / Same Path Different Identity / Excluded / Permission Denied / Changed During Scan / Unexplained（样例保存在 JSON）。
- 受控夹具验证：30/30 条目精确一致、unexplained=0（开发阶段运行；见 `progress.md` 历史记录）。
- 真实结果（单轮，参考 walk 在索引构建后执行）：

| 范围 | 参考条目 | 索引条目 | 同路径同对象 | ReferenceOnly | MuxlayerOnly | 身份/类型差异 | 同身份大小差异 | 权限失败 | 其他卷跳过 | Unexplained |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 开发目录 | 880,640 | 880,632 | 880,629 | 8 | 0 | 3 | 4 | 2 | 0 | 15 |
| HOME | 2,933,236 | 2,932,706 | 2,932,688 | 530 | 0 | 18 | 25 | 3 | 0 | 573 |
| 内部盘 `/` | 4,375,271 | 4,374,244 | 4,374,048 | 1,180 | 153 | 43 | 106 | 288 | 1 (+/System/Volumes firmlink skip) | 1,482 |

- 契约条目：Excluded 在 coverage 中为 0（索引 scope 未额外排除 path，内部盘协调器 status 有 excluded_count=1 属于 scope 级排除）；Changed During Scan 未单独快照前后，归入残余差异；permissionDenied 如上。
- 真实残余：样本显示 socket/git fsmonitor IPC/应用数据库/log/cache 等运行期写入；未逐项证明全部非漏扫，不能宣称零漏扫；因此反向对账=PARTIAL，需后续静态快照/双次参考扫描闭合。
