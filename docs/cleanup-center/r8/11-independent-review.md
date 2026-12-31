# R8 独立评审与修复闭环

评审方式：独立子代理对 `09f7bc3..工作区` 全部 R8 改动做正确性/安全/数据安全评审，只报告有具体失败场景的问题。以下 8 项 + 1 项低风险均已在最终验收前修复。

| 严重度 | 问题 | 触发场景 | 修复 | 验证 |
|---|---|---|---|---|
| 高 | 全盘扫描把 `/` 当成工作树可见范围并写入 `authorized_roots` | 仓库在 `/Users/...`，`git worktree` 位于 `/Volumes/Ext` 或 `/opt`，可被识别为可移除且通过根校验 | 全盘工作树可见根收窄为 `/Users`；`authorize_full_disk_worktree` 拒绝 `/Users/Shared`、home Library/缓存噪声及 policy 排除路径；`outside_roots` 由 `/Users` 计算 | `r8_full_disk_dev_test`（5 项）通过 |
| 高 | 扫描协调器在 `scopeGet` 失败时静默回退 EntireMac | IPC/后端错误或保存的自定义范围失效时按整盘扫描 | 移除 catch 回退；`fallbackUsed=true` 直接失败并提示重新选择范围 | tsc + 最终 Desktop 全流程 |
| 高 | 设置页丢弃已有目录/Home 范围并显示“整个 Mac”；外接磁盘开关会覆盖范围 | 老用户 `scan_scope=directories/home`，拨动开关被扩大为整盘 | 识别 `directories/home` 如实显示“自定义扫描位置/主文件夹”，禁用外接磁盘开关，提供显式“改为扫描整个 Mac”按钮 | 最终 Desktop 设置页断言（自定义范围真实显示）+ Home 默认“整个 Mac” |
| 高 | 协调器把 Smart 失败/外部取消阶段当作成功完成 | Smart `state=failed` 或阶段被取消，最终仍显示 completed | 每个阶段完成后读取权威状态，`failed` 抛错、`cancelled` 置 cancelled；Smart 阶段补最终状态检查 | `cleanupScan.ts` 状态分支 + 最终 Desktop 扫描完成 |
| 中 | 推荐清理轮询上限 12 秒会把长 Dev 清理误报 unknown，并继续启动 Smart 计划撞全局互斥锁 | 大量 Rust 缓存清理 >12s | 轮询上限提升到约 10 分钟；Dev 结果未确认时不启动 Smart（`smartDeferred`），弹窗如实显示未开始，重试时在 Dev 有结果后执行 Smart | R8Fixes + 最终 Desktop 推荐清理（含隔离结果断言） |
| 中 | `HOME_NOISE_DIRS` 全局生效，显式 dev 子目录中同名项目被漏扫 | 显式目录 `Develop/Applications/...`、`Develop/Music/...` | 仅当扫描根为 `/` 或用户整个 home 时启用 home 噪声剪枝；新增回归测试 | `explicit_subdirectory_root_keeps_project_named_like_home_noise` 通过 |
| 中 | 协调器超时/轮询异常时不取消后端任务 | 30 分钟超时或状态 IPC 抛错后任务仍占用 | 新增 `cancelPhase`，catch 中按当前阶段取消；超时路径进入 catch 统一取消 | tsc + 单元逻辑复核 |
| 低中 | 重启恢复历史快照时把全盘扫描的 `authorized_roots` 清空 | 整盘扫描后重启，历史项目 reveal 返回 PROTECTED | 仅在显式 `dev_roots` 非空或快照为空时回退 `dev_roots`，保留已发现的认证根 | 编译 + 恢复代码复核 |
| 低 | 概览推荐字节数包含过期 Smart/Dev 结果 | 文件计划成功后 generation 变化，概览体积与弹窗实际项不一致 | `recommended_cleanup_bytes` 只计非 stale 的 Smart/Dev 推荐值 | tsc + 最终 Overview 扫描/清理 |

结论：未发现仍未处理的必改 correctness/security 问题。
