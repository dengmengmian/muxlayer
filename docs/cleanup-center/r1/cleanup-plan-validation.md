# 清理计划与执行状态机验证

- 输入仅候选 ID 列表；后端从当前权威快照取候选，过滤无效（`CLEANUP_PLAN_INVALID_ITEM`）、零选择（`EMPTY_SELECTION`）、去重、逐个 `revalidate_candidate`（授权根 → 保护/排除 → 项目/profile 路径 → Cargo 版本验证 → 与快照一致的 cargo metadata（target/build/workspace）→ 锁身份与 idle → 精确单元快照 → 项目路径保护）。
- 计划名册：`id/scan_id/generation/confirmToken/createdAt/expiresAt(5–60 min, 默认 10)/items/skipped/totals`；仅保存后端权威候选副本；创建后不可追加/替换；前端确认目标与后端 items 完全一致。
- `PlanStore`：最多保留 20 个；`Pending → Running` CAS 一次；`begin_execute` 校验 token（错误 → `INVALID_INPUT`）、过期 → `PLAN_EXPIRED`、已执行 → `PLAN_ALREADY_EXECUTED`、缺失 → 明确错误；执行时再次校验扫描 generation/scan_id 与 `stale`。
- 执行：按 profile 分组，按锁路径字典序非阻塞获取构建锁并持有至该组删除结束；每组/每项再 revalidate（只缩小/跳过，不新增）；规划后出现保护规则、锁占用/替换、内容/目录身份变化、路径越界、构建锁缺失 → skip 并记录原因；若全部跳过则返回首因且不删除。
- 保护/构建变化示例：`22b-build-in-progress-plan.png` / `23-build-conflict-result.png` 真实 UI 显示 2 skipped、0 freed；生成计划后修改保护规则负控在 `tests/plan_execute_test.rs` 中验证。
- 执行器：仅 `delete_unit`（见 `filesystem-safety-validation.md`）；取消在文件间检查；已取消前完成的项保留结果，不回滚；`history` 先写 `Running` 意图再执行，启动时 `mark_interrupted_history` 将遗留 Running 标为 `RecoveryRequired`（Interrupted），不自动续跑。
- 测试：`tests/plan_execute_test.rs` 6 项（计划校验/状态机、单项目清理重建、负控集合、批量跳过受保护/构建中、执行中取消、非当前 scan 不扩权）；前端 `PlanDialog.test.tsx` 锁住结果原因本地化与部分完成计数。

## 审计修复

- manager 策略/roots 变更与执行启动的竞态（锁内加载策略、mutation 序列化/执行中拒绝、roots 持锁校验保存标 stale）。
- `scan_result_json`/`rust_probe_json` 对 stale 快照返回 `PLAN_EXPIRED`（不再把旧快照当有效结果）；store `loadScanResult` 使用请求序号+scanId 守卫，`saveDevRoots`/`startScan` 使旧请求失效。
- 执行器 `lock_matches` 收紧为锁路径与身份都必须完全相等（防御性，当前扫描结构下不可达）。
- 实时重新执行 `cargo --version` 验证（计划创建与执行前），不再只信任扫描快照的 Cargo 版本。
- panic 兜底文案改为明确“可能已有部分删除且不会恢复，请重新扫描核对”；残余：panic 路径仍无逐项增量结果可写回历史（见 `known-limitations.md`）。
