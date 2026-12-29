# 测试隔离与验收完整性

## 1. 测试 Profile 与 WebKit / 正式数据隔离

- 历史 REAL-01 风险：只换数据目录仍可能让 WebKit 向生产 `~/Library/WebKit/com.mengmian.agentgate` 写 localStorage。
- R7 方案：
  - 验收构建使用独立 Bundle Identifier **`com.mengmian.agentgate.cleanup-r7-acceptance`**（`tauri build --config '{"identifier":"..."}'`），并在编译期设置 `MUXLAYER_DATA_DIR_ID` 同一值；`Info.plist` 校验一致；
  - App Data/DB/Caches/HTTPStorages/SavedState/WebKit 均落在测试 ID 下；测试 `HOME` 为 lab HOME（真实全盘只读验收使用真实 HOME，但应用持久化仍走测试 ID，不覆盖生产路径）；
  - 正式数据 sentinel：对 `~/Library/WebKit/com.mengmian.agentgate`、`Caches`、`Preferences/*.plist`、`HTTPStorages`、`Saved Application State`、`Application Support/com.mengmian.agentgate` 及 `Library/LaunchAgents/LaunchDaemons` 仅记录元数据（路径/类型/大小/mtime），运行前后比对；不读取生产文件内容。
  - 验收结果（pre-final Debug）：R7-SCOPE 与 R7-MEMORY 与 R7-REAL 的 sentinel 差异均为 **0**；测试产物只出现在测试 bundle ID 下；R7-REAL 结束后清理测试 ID 产物（WebKit/Caches/AppSupport），清理后再测 sentinel 仍为 0。
- 生产构建清洗：`scope_api::sanitize_settings/sanitize_rules` 仅在非测试构建生效；过滤 dev_roots/app_extra_dirs 中不存在或实验目录、解析 `scan_scope_json` 过滤无效/实验目录、过滤指向实验目录的 exclude 规则。隔离测试构建保留实验路径。测试路径污染负控（SCOPE-13 相关）由 `cleanup_r7_test` 覆盖。

## 2. 恒真断言与假阳性修复

审计 F 定位并修复的 3 处恒真：

| 文件 | 原问题 | 修复 |
|---|---|---|
| `s_r5_disk.py:145` | `sc.check(..., True)` 面包屑断言恒真 | 真实读取面包屑文本并验证层级 |
| `s_real_readonly.py:138` | 智能清理推荐段断言恒真 | 真实检查“推荐清理/可手动确认/受保护”段与内容 |
| `s_sfltool.py:158` | 源码静态零调用断言恒真 | 真实扫描产品源码中 `sfltool` 调用并检查命中集合 |

其它修复：`s_r6.py` 死分支/未用变量、`s_cross.py`/`make_r3_lab.py` 死分支、`Scenario.finish` 防止 0 检查当 PASS、记录 `expected_checks/executed_checks/script_sha256/dirty/bundle_id/app_data_dir/binary_sha256`、run 脚本移除 `|| true` 并 `set -euo pipefail`。

独立审计 G 对 R7 脚本的二次收紧：

- `s_r7_scope.py`：`same-size.bin` 从 900,000 B 提高到 1,100,000 B，确保超过 1 MB 阈值后真正进入指纹/哈希/逐字节阶段（此前会在大小过滤被剔除造成空转）；fixture 树 hash 在恢复权限后比较；排除项添加用真实按键提交并校验字段值，避免路径输入截断。
- `s_r7_perf.py`：反馈测量报告原始值 + AX dump 基线并估算 UI 反馈（避免 AX 200ms 开销混入）；`feedback_ms=None` 不再格式化崩溃；取消未观测到时只记 note、不伪造 PASS；30k 数据集新增 300 个 ≥1 MiB 且 ≥256 KiB 快照下限的文件，使 large/dupes 复用处理真实快照条目；搜索 debounce 320→120ms。
- `s_r7_real.py`：进度要求 ≥2 个不同进度值；阶段断言取消时间短路；修正扫描进度文案（“已处理”）、长扫描等待循环、大文件选中文本、真实 HOME 下测试 DB 只读查询、阶段词（枚举文件/指纹/SHA-256/逐字节一致性确认）；sfltool 检查措辞改为“结束时未观察到”。
- `s_r7_memory.py`：10 次页面切换要求真实应用行 ≥10；补充空闲 ≤200 MiB、基础发现 ≤5s、缓存刷新中位 ≤1s 断言。

## 3. 负控与反假阳性

已存在的有效负控/失败证明：
- 逐字节比较变异字节测试：篡改重复副本一字节后不得成组；
- 保护 schema 缺失导致计划创建拒绝（而非空策略放行）；
- 只读 DB 下状态写失败必须传播；
- 权限 chmod 0 目录必须报告部分结果与权限分组，恢复权限后重扫才完整；
- 无效/删除自定义范围回退 Entire Mac，有效自定义范围保留；
- 测试路径清洗负控（工程/实验目录被过滤）；
- 生产 sentinel 前后状态检查（真实验收中差异 0）；
- scope fixture 中 3 副本移 1 留 2（最后副本保护）。

**未完成**：完整负控脚本（逐关键断言故意破坏输入验证其失败）与完整故障注入自动化未在最终候选全部执行。

## 4. Release R6-02 焦点问题

`s_r6.py` 已修复：
- 记录目标 System Settings PID 集合与前台 PID；打开后通过 `wait_settings_open` 轮询实际进程/焦点状态而非固定 sleep；
- 不修改系统设置，仅点击产品“打开登录项与扩展设置”后使用 `restore_muxlayer_focus` 轮询等待 MuxLayer 回到前台且主窗可访问（15s）；
- 测试结束时只退出测试过程中新启动的 System Settings；失败记录前台应用/窗口与截图。
- **限制**：修复后的 R6-02 未在最终候选 Release/ Debug 重跑（最终 GUI 被锁屏阻塞，pre-final 也未运行），门禁 `RELEASE_FOCUS_RECOVERY` 只能标 PARTIAL/BLOCKED。

## 5. 验收工具可维护性

- 所有脚本、fixture 生成器、Swift AX 工具源码（`r3ui.swift`/`r3win.swift`，`r23ui.swift` 同源复制）、`build_tools.sh`、`r7lib.py`、`r7env.sh`、R2.3 生成器全部迁入 tracked **`scripts/cleanup-acceptance/`**（39 文件，752KB；构建产物 r3ui/r3win 与 evidence 被 .gitignore 忽略）；不再依赖 gitignored docs/dev 临时工具。
- 历史 `docs/dev/cleanup-r3-final` 与 `docs/dev/cleanup-center-r2-3/tools` 仅保留为参考，不作为交付工具。

## 6. 验收完整性仍未闭合项

- R2.3 36 场景完整重放（现有 `s_r23.py` 仅覆盖子集，且未在最终候选运行）；
- R3 86 / R4 75 / R5 Disk 42 / Large 36 / Dupes 63 / R6 29 / CROSS 25 / SFTOOL 14 / Q 19 / REAL 20 / UI 17 / STAB 28 未在最终候选 Debug+Release 全部重跑；
- 完整视觉矩阵（浅/深色、中/英、小/常用/最大化窗口）截图复核只有 pre-final 部分截图；
- 上述均如实标 PARTIAL / NOT_RUN_FINAL，不纳入 PASS 计数。
