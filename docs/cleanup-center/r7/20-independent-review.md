# 独立审计与复核

## 1. R7.0 六个独立审计（Agent A–F，只读）

| Agent | 范围 | 关键发现（全部进入缺陷账本） |
|---|---|---|
| A — Application Memory & Native Performance | 13GB 复现/归属/图标/Rust/前端 | 主进程 RSS 真实 13.8/13.3GB；`iconForFile` 全尺寸 1024² 解码无 autoreleasepool + 78 并发 IPC + IconServices 缓存；刷新 8.3s 由 path_size/codesign/mdls 主导；测量方法有效 |
| B — Filesystem & Full Disk Scope | 全盘语义/APFS/权限/云文件 | 无 ScanScope；250k 节点截断；APFS 同 dev/firmlink 边界不可靠；SF_DATALESS 未识别可触发云下载；旧 root 禁令先于 canonicalize；卷分类/覆盖缺失 |
| C — Data Integrity & Cleanup Safety | 权限边界/DB/隔离区/恢复/特殊路径 | Critical 非 UTF-8 lossy 撞名风险；DB 写失败吞掉；purge 卡 state；restore 无 restoring；policy_now 空策略兜底；keep 重复哈希；lexical_under lossy |
| D — Product UX & Internationalization | 默认范围/交互/i18n/污染 | 无默认整个 Mac；长路径控件杂乱；动态英文残留；测试路径污染风险；阈值不一致/警告堆叠/a11y |
| E — Scan Performance & Scalability | 复用/锁/克隆/哈希/排队 | 磁盘全局锁跨 I/O + 整快照克隆；三模块重复遍历无复用；重复文件文档虚称逐字节比较；取消/测试固定等待问题 |
| F — Acceptance Integrity | 454 检查/36 场景/恒真断言/假阳性 | 3 处恒真 `sc.check(..., True)`（s_r5_disk:145, s_real_readonly:138, s_sfltool:158）；R2.3 仅子集重放（非完整 36）；Release R6-02 焦点根因；隔离 bundle id 缺失；工具在 gitignored 路径且 r3ui 无源；envelope 缺陷 |

## 2. 最终独立复核 Agent G（只读静态审计当前 R7 变更）

结论：**未发现扩大删除权限或导致数据丢失的 Critical/High 缺陷**；确认以下真实问题并已修复（commit `30c06bf`）：

| 级别 | 位置 | 问题 | 修复 |
|---|---|---|---|
| High | `dupes.rs` 派生覆盖率 + `dupesj` | 快照派生的 dupes 用本次空错误重算 partial/complete/计数，权限部分快照会显示“完整扫描”；总数被重复组字节覆盖 | 保留快照 partial/complete/权限/跳过/totals，仅 terminal（取消/截断/失败）覆盖；新增回归测试 `dupes_snapshot_preserves_partial_coverage_and_scanned_totals` |
| Medium | `diskj.rs::refresh_node` / `disk.rs` | refresh 克隆整树、`base` Arc 不释放、丢 scope 排除、cancel 恒 false | slot 取出 Arc（`try_unwrap` 零克隆常见路径）、失败恢复、传 scope 排除、文档更新；cancel 保持（见限制） |
| Medium | `snapshot.rs::incremental_refresh` / `scope_api` | 不更新 meta totals/counts；未 bump generation 使派生视图 stale，注释与实现不符 | 更新 totals/files_total/dirs_total（按 recorded 差值）；bump generation 并给新快照绑定新代际 |
| Medium | `scope_api.rs::sanitize_settings` | `is_test_lab_path` 对 JSON 字符串前缀匹配恒假，保存的实验 scope 不清洗；单测喂原始字符串掩盖 | 解析 JSON 过滤 directories 中无效/实验目录，空目录回退；测试使用真实序列化 JSON |
| Medium | `scope.rs` / UI | 排除项未 canonicalize/大小写与 ProtectionPolicy 不一致；policy 排除配额排在用户后可能被挤掉；warnings 原始英文 token；文档 50/200 与代码 20/100 不符 | 已存在排除 canonicalize；policy 优先配额；warn i18n 映射；文档修正 20/100 |
| Medium | `platform.rs` mdls / `fileplans.rs` DB 池 / `dupes.rs` hidden / `DiskAnalysisPage` failed / `Large/Dupes` planError | mdls 缓存 None 且无 TTL；“最近使用”整会话陈旧；DB 连接池获取失败不入 history_item_errors；快照 dupes 跳过隐藏文件而直扫不跳；失败扫描页头显示“已完成”；planError 通用码吞详细原因 | 5s TTL 且只缓存 Some；DB 池 Err 记录错误；移除 FILE_HIDDEN 文件过滤；failed 三态；本地化标题 + 详情 |
| Low | `disk.rs`/`scope.rs`/`snapshot.rs` | 非 UTF-8 目录未计 skipped_special；整盘 unknown 口径近似；排除不存在路径大小写等 | 非 UTF-8 目录计入 skip；其余记录为已知限制 |
| 验收脚本 | `s_r7_scope/perf/real/memory.py` | same-size pair 低于 1MB 阈值空转；30k 数据集 1KiB 不进入快照复用量级；cancel 未观测到 `True` 伪造 PASS；feedback None 格式化崩溃；进度单点/阶段时间豁免；弱标题断言；硬编码中文/生产 sentinel 可误报 | 已全部按审计建议收紧（fixture 1.1MB；300 个 ≥1MiB 文件；取消仅 note；反馈安全格式化；进度≥2 不同值；阶段不豁免；真实行数断言等）；最终候选因锁屏未重跑 |

审计 G 核实无问题项（摘要）：删除权限未因全盘扫描放宽；保留副本/身份/全量哈希/逐字节链完整；snapshot 身份 mtime 公式一致；validate/reusable 门禁完整；云占位/软链/挂载边界；非 UTF-8 计划与移动防线；quarantine/restore 状态机；前后端命令/bindings/i18n 键一致；`path_to_dir` 重复内存已移除。

## 3. 修复后二次复核

- 核心/ Tauri / 前端自动化测试与 clippy 在 `30c06bf`（含 `8b175e0` 之后所有修改）全部重新通过（1437 root / 2215+4 Tauri / 1104 frontend）。
- 针对 `30c06bf` 的二次静态复核（refresh lifecycle/dupes coverage/incremental generation/sanitize JSON/排除 canonicalize/mdls cache）使用独立只读 subagent 执行；若其提出额外确认问题将追加修复；截至本文件撰写时最终自动化检查与上述回归测试通过，最终 GUI 复核被锁屏阻塞。
- 独立审计的局限：所有审计均为静态/自动化+pre-final 实测；未在最终候选真实 UI 上复核，因此最终结论保持 PARTIAL/BLOCKED，不宣称整体 CLOSED。


## 4. 修复提交的二次独立复核（Agent G2，只读）

对审计修复 commit `30c06bf` 的增量复核确认了 3 项 Medium / 3 项 Low 并已由后续提交 `2664811` 修复：

| 级别 | 位置 | 问题 | 修复 |
|---|---|---|---|
| Medium | `diskj.rs::refresh_node` / `start_disk_scan` | 取空 `slot.result` 导致刷新期间 `disk_state` meta=null、`disk_node` NOT_FOUND；刷新未阻止并发全量扫描；仅比 version（恒 1）会让旧刷新覆盖新扫描并清空共享快照；失败分支可覆盖新 job phase | 保留旧结果在 slot（刷新期间可读）；增加 `refreshing` 标志拒绝并发全量扫描；发布用 `scan_id + version` CAS；失败不再写回/改其他任务状态；`RefreshGuard` 确保复位 |
| Medium | `scope_api.rs::sanitize_settings` | 静默删除不存在/未挂载用户目录导致 `{path}:not_found` 警告与 `fallback_used` 丢失，外接盘未挂载时静默放宽为 EntireMac；测试从 fallback_used 退化为只查根 | 生产清洗仅剔除已知 test-lab 路径；缺失/未挂载目录交由 `resolve_scope` 产出 warning/fallback_used 并保留原配置；测试恢复断言 `fallback_used=true` |
| Medium | `snapshot.rs::incremental_refresh` | 用 `SnapFile` 求和反推 meta totals/files_total/dirs_total 口径错误（硬链接、小文件、包内目录） | 撤销该重算：incremental 只更新 `recorded_files/version/refreshed_at_ms`；meta totals 保持基准扫描口径并明确列为已知限制 |
| Low | `scope_api.rs` | 对任何非空 scope JSON 重新序列化导致键序不同，`scope_set` 比较恒不等，每次保存清空共享快照 | 仅当确实过滤 test-lab 条目时才用 `ScanScope` 结构体重序列化，否则原字符串不动 |
| Low | `scope_api.rs::incremental_refresh_scope` | 刷新结束无条件 bump/覆盖共享快照，可能与 scope 变更/全量扫描/并发增量互相覆盖 | 锁内 `Arc::ptr_eq` CAS 当前快照，不一致返回 `PLAN_EXPIRED`；一致后 bump generation 并写入新快照 |
| Low | `scope.rs::normalize_exclusion` | 符号链接排除路径 canonicalize 会解析到真实目标目录（多排除真实目标而非漏排除） | 记录为已知限制；实际只读保护更强，不引入漏排除 |

二次复核也确认 dupes coverage/隐藏文件/非 UTF-8 计数/mdls/DB 池/前端文案/脚本收紧无新问题。修复后 root 1437/Tauri 2215+4/前端 1104/clippy 全部重跑通过，最终 Debug/Release 已重新构建（SHA 见 00/22）。
