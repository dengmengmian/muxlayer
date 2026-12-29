# 工程、独立审计与问题台账

## 独立审计覆盖

- 角色：构建/文件系统、Worktree/扫描零副作用、前端/交互、性能内存方向均按只读审计方式审阅完整 diff/未改直接依赖/测试/异常路径与运行证据；无独立外部 Agent 可用时采用分离阶段二次审查，并如实说明独立性限制（主执行者对最终证据负责）。
- 已修复 finding：W-1(High, 再生 verdict 需 doc/examples/general blockers 为空)、W-2(High, submodule 禁止自动移除)、S-1(High, 全局缓存白名单)、W-3(Medium, worktree 锁缺失/Unknown 保守阻止)、W-5(Low, prune policy 重查)、S-2/S-3/S-4/S-5/P-1/G-1（命令 env/缓存路径复核/proc 进程组等）、R2.2 性能内存中风险（CGU 全量读）、R2.3 Desktop 新发现 D-1（Git 权限失败误判）、D-2（硬链接结果文案）。
- 保留边界：W-4 revalidate→git remove 极小 TOCTOU（git 自身拒绝，无 force）、W-6 cherry failure 归类 Unmerged/Unknown 保守、AX 焦点恢复不可观测。

## 问题统计（本轮验收发现）

| 严重程度 | 发现 | 已修复 | 未修复 |
|---|---:|---:|---:|
| Critical | 0 | 0 | 0 |
| High | 3 | 3 | 0 |
| Medium | 4 | 4 | 0 |
| Low | 3 | 2 | 1（AX 焦点恢复观察） |

含首轮真实失败证据：D-1 首次 E2E-10/29 出现 Skipped/PROTECTED with Permission denied → 根因 `lower.contains("locked")` 命中路径 `locked-parent` → 红灯测试 `git_permission_failure_is_not_misclassified_as_protected_skip` 复现 → 改为匹配 Git 失败行 → 10/10 worktree_remove tests 绿 → 最终二进制 1completed+1failed 复验。D-2 首次 E2E-23 输出 freed 12,222,464 B 同时文案称 648KB 未计入 → 根因执行按 live nlink 累计共享/最后链接释放而文案沿用计划估算语义 → 红灯 `describes transient shared-hardlink usage...` → 中英文案改“still shared when unlinked” → 7/7 PlanDialog tests 绿 → 最终二进制实测显示新文案。

## 独立实现边界

仅使用 Rust 标准库、仓库既有通用依赖（serde/serde_json/walkdir/rustix、测试 tempfile）、官方 Cargo/Git/Pip/Go 能力；未复制或包装腾讯柠檬、Pearcleaner、Mole、AgentDisk、cargo-sweep、Worktrunk、Kondo；未新增依赖；无 unsafe（核心 forbid）。未添加 R3 功能。
