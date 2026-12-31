# R8 真实 HOME 只读验收

- 构建：同一隔离验收 app（数据目录 ID `com.mengmian.agentgate.cleanup-r8-acceptance`），`HOME` 为真实用户 HOME，仅执行扫描/查看；不触发清理、不卸载、不恢复、不清空隔离区。
- 脚本：`scripts/cleanup-acceptance/s_r8_desktop.py --mode home`。
- 结果：`9 passed / 0 failed / 390.4s`；全盘只读扫描 `365.8s`。
- 证据：`/private/tmp/muxlayer-cleanup-r8-evidence/result-home.json`（外部临时目录；未提交真实 HOME 截图/文件名）。

## 关键实测

| 观测 | 结果 |
|---|---|
| 默认扫描范围 | 无“添加开发目录”前置；真实整盘扫描（/Users 下的项目被发现） |
| 开发项目自动发现 | 1304 个项目、项目占用 121 GB、可清理 73.0 GB、受保护 130 个；只读提示“无法访问 2 处，结果可能不完整” |
| 设置页范围 | 新数据目录默认为“整个 Mac” |
| 只读安全 | `cleanup_history=0`、隔离区 0 项 |
| 真实用户文件 | prod 侧 sentinel（生产 MuxLayer WebKit/Cache/Preferences/Application Support 等）元数据 0 变化；未触发任何清理/移动/删除 |
| 原始扫描数据 | 不进入仓库；仓库文档只记录汇总数字 |

限制：真实 HOME 扫描耗时约 6 分钟（包含整个 /Users 项目发现、应用缓存检查），属于本机数据量下的实测基线；未做真实 HOME 任何破坏性操作。
