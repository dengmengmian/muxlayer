# 安全、数据完整性与 sfltool 事件

- 文件操作全部在可信 Core 执行：fd 相对 openat(O_NOFOLLOW/O_DIRECTORY)、同卷 rename、`renameat_with(NOREPLACE)` 原子不覆盖；隔离/恢复两阶段 journal + 启动 reconcile；恢复冲突不覆盖任何现存文件；跨卷拒绝；purge 仅在用户显式勾选确认后执行。
- 计划安全：前端不能提交任意路径；计划由后端根据扫描缓存生成，执行前重新校验路径规范化、保护策略、文件身份、应用运行状态、重复组保留副本（保留副本变化/缺失整组停止）。
- 保护范围：系统应用只读、自身、运行中/状态未知应用、共享容器、数据库/虚拟机/照片图库/邮件/浏览器 Profile、密钥/环境文件、开发仓库内部与构建安全策略；L3 名称相似不可选；缺失/未知归属默认不选。
- 真实环境隔离：真实 HOME 只读扫描使用编译期隔离数据目录；破坏性验收全部在 `/private/tmp/muxlayer-cleanup-r3-final-*` 隔离 lab，哨兵文件保持不变。
- 独立审计发现并修复：智能清理取消未贯穿、磁盘根节点刷新 root_id 失效、隔离列表 >500/reconcile >1000 不可达、重复文件读取 TOCTOU（O_NOFOLLOW+fstat）、全跳过误报失败、废纸篓部分失败假成功、运行中应用隐藏选中、英文文案泄漏（主要计划/说明/警告已映射，少数动态后端错误见 known-limitations）。

## sfltool 管理员授权弹窗事件
- 实际来源：本轮主 Agent 在现状探测时直接执行约 5 次 `/usr/bin/sfltool dumpbtm`，父进程为 Claude Code shell；不是产品代码/验收脚本/自动化测试，也无定时/并发/重试。
- 处置：产品**永不调用 sfltool**；R6 仅读 plist + 非特权 `launchctl list/print`（有界并发 4）并对系统登录项给出系统设置深链引导；核心仅保留纯解析函数；适配层固定空 BTM 记录与 `btm_readable=false`。
- 验证：SFTOOL-01 通过 14/14（冷启动、页面切换、重复刷新、后台空闲、启动项扫描、并发刷新，全程无 sfltool/特权子进程，进程命令匹配排除脚本自身 tee 日志误报）；产品 Rust 源码无可执行 sfltool 调用。
