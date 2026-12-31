# 真实 Mac 全盘只读验收（Final）

## 1. 执行
- 最终清理验收候选 Debug `082c83ff…` 与 Release `22b4b6a4…`，隔离 bundle ID `com.mengmian.agentgate.cleanup-r7-acceptance`。
- 默认范围“整个 Mac”（`/`，内部启动卷）；真实 HOME 只读扫描；`R7-REAL-FULLDISK-DEBUG` 22/22、`R7-REAL-FULLDISK-RELEASE` 22/22。
- 统一候选 `2489a12b…` / `184d7032…` 重新验证默认 Entire Mac 契约（R7-SCOPE 33/33）；真实全盘完整矩阵证据绑定清理候选（Cleanup 产品子树一致）。

## 2. 结果摘要

| 指标 | Debug | Release |
|---|---|---|
| 文件 / 目录 | 4,503,734 / 806,707 | 4,592,304 / 817,934 |
| 已统计占用 / 逻辑大小 | 621 GB / 693 GB | 766 GB / 838 GB |
| 无权限目录 / 用户排除 / 系统保护 / 云端占位 / 特殊跳过 / 已跳过总 | 937 / 0 / 1 / 73,051 / 0 / 938 | 937 / 0 / 1 / 73,051 / 2 / 940 |
| 已扫描卷/已发现卷 | 1 / 14 | 1 / 14 |
| 未归属空间（近似口径） | 62.8 GB | 61.7 GB |
| 部分完成披露 | `permission_partial` | `permission_partial` |
| Disk 扫描耗时 | 106.0 s | 108.1 s |
| Large 快照复用 / Dupes | 1.04 s / 434.3 s | 1.06 s / 23.7 s |
| 主进程峰值 / WebKit 峰值 | 759.7 MiB / 429.0 MiB | 779.7 MiB / 418.0 MiB |
| 历史清理记录 / sentinel 变化 | 0 / 0 | 0 / 0 |

- 覆盖报告诚实显示部分原因（权限不足），未将不可访问范围虚报为完整；系统保护项、云占位（SF_DATALESS）、外接卷/网络卷/快照均在 1/14 卷中未纳入扫描并披露。
- 大文件/重复文件复用同一共享快照，脚本 result 的 detail 记录 `reused=True`（Debug large 1038ms / dupes 434303ms，Release large 1064ms / dupes 23695ms）；重复文件阶段词（大小分组→指纹→SHA-256→逐字节一致性确认）在真实页面检查。说明：旧版断言仅锁定“扫描覆盖报告”出现，`reused=True` 记录在证据 detail 中；该断言弱点已进入缺陷账本，若需脚本收紧须重跑真实全盘。
- 目录树浏览、分页/筛选、清理入口仅对只读卷禁用（“当前卷为只读挂载：仅分析，不提供清理入口”）。

## 3. 数据保护
- 真实环境仅只读；未删除/移动/重命名真实文件、未卸载真实应用、未改系统设置、未改生产 DB/WebKit、未改真实工具链、未下载云端占位文件、未调用 sfltool。
- sentinel 核对包含真实 HOME/关键目录/LaunchAgents/LaunchDaemons 与生产 DB/AppSupport（0 变化）；外部并行生产进程的运行时缓存写入在存在外部进程时按路径类别聚合排除（非按 PID 逐写入追踪），不作为测试写入；生产 AppSupport/DB 与 test-ID 路径始终严格（见 25 L11）。
- 已知限制：未请求 Full Disk Access 等额外权限；外接卷未在真实硬件上扫描验收；Windows/Linux OUT_OF_SCOPE。
