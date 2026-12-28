# 数据安全负控清单

真实临时项目上的负控结果（核心集成测试 + Desktop 实测）：

| 类别 | 负控 | 期望 | 结果/位置 |
|---|---|---|---|
| 文件保护 | 源码/配置/.env/pem/SSH 示例/Git 元数据/最终二进制/未知文件/用户保护目录/共享 target | 不进入候选或被跳过 | protection_test、scan_rust_test、worktree_test、UI gamma/shared1/shared2/beta |
| 计划安全 | 零选择、无效候选 ID、过期、已取消、已执行、重复 token、空计划 | 拒绝 | plan_execute_test::plan_creation_validation_and_plan_store_state_machine |
| 计划安全 | 计划后修改文件内容/重命名/新增未知/目录替换 | 跳过并保留 | plan_execute_test::negative_controls_changed_content_missing_lock_protection_rename_expiry_and_busy_lock |
| 计划安全 | 计划后新增保护规则、锁缺失/被目录替换/被占用 | 跳过不删 | 同上 + manager 修复后锁内策略 |
| 计划安全 | 非当前 scan/generation 的计划 | 拒绝/不扩权 | plan_execute_test::plan_from_non_current_scan_is_not_silently_expanded |
| 计划安全 | 批量中受保护项目、构建中项目 | 仅清理合格项，其余 skip | batch_execution_skips_protected_and_busy_but_cleans_eligible + Desktop batch 5 items |
| 文件系统 | symlink session/文件/父目录逃逸；硬链接；多层目录；跨卷；非 UTF-8；快照后换 symlink；目录被移走/替换；新文件出现 | 不跟随/不误删/释放量正确/保留 | fs_safety_test 11 项 |
| 执行 | 执行中取消（0 文件已删 → Cancelled；已删部分文件 → PartiallyCompleted + 不恢复提示） | 已删不回滚，其余项取消 | `cancel_midway_keeps_completed_items_and_cancels_the_rest` + Desktop 真实取消（1 completed + 1 partial，28 KB + 8.29 MB freed） |
| 执行 | 部分失败/权限不足/被占用 | 失败/跳过不计成功字节 | fs_safety_test、scan_rust_test（permission_denied/incomplete）、plan_execute_test 负控 |
| 应用重启 | 遗留 Running 历史 | 恢复为 Interrupted/RecoveryRequired，不自动执行 | Desktop 重启截图 `28-restart-cleanup.png`/历史 Interrupted 行；store 单测 |
| 保护策略 | 非锚定多段 pattern `**/target` 覆盖后代 | 保护 | 审计发现→修复→`non_anchored_pattern_with_multiple_segments_protects_descendants` |
| 工作树 | ignored `.env`/`secret.pem` 等 | ignoredProtected 提示，不删除 | worktree_test |

误删/用户数据被修改：**无**。发现的首轮失败均在 `issue-ledger.md` 记录并由回归测试锁住。
