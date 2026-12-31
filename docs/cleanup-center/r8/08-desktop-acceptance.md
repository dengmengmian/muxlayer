# R8 真实 Tauri Desktop 验收（隔离 Lab）

- 构建：debug Tauri app bundle `src-tauri/target/debug/bundle/macos/MuxLayer.app`，独立数据目录 ID `com.mengmian.agentgate.cleanup-r8-acceptance`（`MUXLAYER_DATA_DIR_ID` 编译期注入）。
- 驱动：真实窗口 `r3ui` AX + 真实输入，脚本 `scripts/cleanup-acceptance/s_r8_desktop.py --mode lab`。
- 夹具：`scripts/cleanup-acceptance/make_r8_lab.py` 每次运行重建 `/private/tmp/muxlayer-cleanup-r3-final-r8-lab`（独立 HOME、应用、RustDemo cargo target、450 个 1.2MB 大文件、18 组重复文件、隔离数据库）。不触碰真实用户文件。
- 证据目录（项目外）：`/private/tmp/muxlayer-cleanup-r8-evidence/`（`result-lab.json`、`screenshots/lab-*.png`，共 38 张 lab 截图）。

## 结果

`62 passed / 0 failed / 198.1s`。关键观测：

| 能力 | 真实观测 |
|---|---|
| 首次概览 | 无“添加开发目录”前置；显示磁盘可用/已用与“开始扫描” |
| 全盘默认扫描 | 一次触发 磁盘→大文件→重复→开发→智能 真实完成，27.4s（lab 范围） |
| 自动发现开发项目 | 无需手动根，RustDemo 自动出现；项目详情展示 624 KB 可清理/1.13 MB 总占用/构建产物/源码构成 |
| 开发子页 | 工作副本空态为友好文案；共享缓存技术路径折叠到“详情” |
| 推荐清理 | 确认弹窗分列“直接删除可重新生成文件”和“移入隔离区”；执行后真实历史 2 条、隔离区 11 项、直接释放 672 KB；RustDemo 源码与 Alpha.app 未动 |
| 智能清理 | 分类列表正常，无 raw internal key |
| 软件卸载 | 应用详情“仅卸载应用”，卸载 Alpha 后真实移入隔离区、可恢复，恢复后 Alpha.app 回到原路径；其余应用仍在 |
| 应用残留/启动项 | 友好名称/只读提示；无 SHA-256/plist/LaunchDaemons 等技术外露 |
| 磁盘分析 | 空间分布/已用可用，无 APFS/挂载点/inode 文案 |
| 大文件 BUG-01 | 1→2→3 页 offset 保持；页 2 选择后页 3 显示“当前未显示”隐藏选择 |
| 重复文件 | 组展开/保留单选/无 hash 细节；19 组单页（跨页选择由 `R8Fixes.test.tsx` 与 store 单测覆盖） |
| 历史/设置 | 历史详情无 Plan ID；设置如实显示 lab 自定义范围并提供显式“改为扫描整个 Mac”，无并发/TTL 等字段 |
| 深色英文 | 深色英文概览/大文件/重复/设置全部英文，无中文残留 |
| 多窗口尺寸 | 960×640、1100×720、1280×800、1440×900 全部缩放成功且无横向溢出 |
| 数据安全 | RustDemo 源码存在、外部 sentinel 未动、个人文档未自动删除、其他应用仍在 |

说明：验收脚本曾发现迭代过程中的错误点击风险，已改为 main landmark 内原子 AXPress（`press_main`/`press_main_contains`）并仅按唯一夹具名 `Alpha v1.2.3` 操作；一次误选真实应用行在确认前被中止并人工核对真实应用仍在 `/Applications/`，之后无任何真实应用操作。正式报告不包含真实用户文件名截图。
