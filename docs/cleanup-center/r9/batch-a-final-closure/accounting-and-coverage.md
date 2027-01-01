# Accounting, Global Candidates and Scan Coverage — Batch A Final Closure

## 1. 已完成的实现

### 1.1 跨模块统一候选模型 (`crates/muxlayer-cleanup/src/candidates.rs`)

新增单一权威模型 `GlobalCandidateSet` / `CleanupCandidate` / `GlobalAccounting`：

- 同一路径跨模块候选合并：`source_modules`/`matched_rules` 并集，风险取最高，
  保护状态取最保守（任一模块 Protected 即不可清理），`default_selected` 与
  `eligible` 统一计算，空间按路径只计一次。
- 父子目录重叠：先按路径深度处理，父目录子项不重复累计；父目录若包含受保护
  候选或包含重复组 keep 路径，整项拒绝（`contains_protected` / `keep_copy`），
  不允许父目录绕过保护或删除 keep。
- 物理身份去重：同一 `(dev, ino_hi, ino)` 硬链接对象只计一次；选中全部链接才
  计入 `estimated_reclaimable_bytes`，仍有外部链接时计入 `shared_bytes` 且可释放
  为 0；APFS full clone 按 `clone_group` 合并为一个数据流，部分选择保守不计可释放；
  `sharing_unknown`/分配未知计入 `unknown_bytes` 且 confidence=unknown。
- 动态选择：`summarize_selection(selected_ids)` 产出 `eligible_bytes`、
  `recommended_bytes`、`selected_bytes`、`estimated_reclaimable_bytes`、
  `protected_bytes`、`blocked_candidates`、`confidence`。
- 7 项单元测试覆盖：跨模块同文件、保护保守合并、父子重叠/受保护子项阻断、
  硬链接部分/全部选择、clone 组部分/全部选择、重复组 keep 路径与父目录阻断、
  未知共享不进可释放。

**限制（必须如实说明）**：该模型目前是核心库能力与测试，尚未接入 Desktop
IPC/清理计划执行路径；真实模块实时结果的 adapter 和 UI 动态选择联动未完成，
因此 `GLOBAL_CANDIDATE_MERGE`/`ACCOUNTING_CORRECTNESS` 仍应视为 PARTIAL。

### 1.2 P01–P20 真实隔离物理释放实验

新测试 `crates/muxlayer-cleanup/tests/r9_physical_release_matrix_test.rs`，全部
写入/删除/隔离/恢复只在 `/private/tmp/muxlayer-r9-a-final-<pid>-*` 临时目录执行；
每次 purge 都断言外部文件内容完整、恢复内容一致与剩余引用数。

| 实验 | 真实观测结果 |
|---|---|
| P01 普通文件 | 1,048,576 逻辑/分配，quarantine→restore 内容一致，purge freed=1,048,576，剩余引用 0 |
| P02 多层目录 | 1,310,720 逻辑/分配，2 文件，purge freed=1,310,720 |
| P03 空目录 | 0 字节，purge freed=0 |
| P04 稀疏文件 | 逻辑 16MiB，分配 0，purge freed=0（不按逻辑长度虚报） |
| P05 同目录硬链接 | 分配 1MiB（去重一次），删一个 freed=0，剩余引用 1 |
| P06 跨目录硬链接 | 分配 2MiB，删一个 freed=0，shared=2MiB |
| P07 外部硬链接存在 | 单 scope allocated 2MiB，estimated_reclaimable=0，purge freed=0，外部内容完整 |
| P08 删除最后硬链接 | purge freed=1MiB，剩余引用 0 |
| P09 APFS 完整 clone | 两文件 attributed 8MiB，allocated 4MiB，clone_aliases=1，删一个 freed=0 |
| P10 APFS 部分修改 clone | 修改后 clone_aliases=0、shared=8MiB、confidence=estimated；purge 保守 freed=0（不超报，外部完整） |
| P11 最后一个 clone | freed=0（APFS 仍保留共享标志，保守处理） |
| P12 符号链接外部 | 符号链接不跟随，capture 拒绝 `symlink_not_allowed`，外部文件完整 |
| P13–P15 同卷隔离移动/恢复/永久清除 | 512KiB，quarantined=512KiB，restore 内容一致，purge freed=512KiB |
| P16 父子目录重叠 | 父目录选择只计一次，selected/reclaimable=1MiB，不重复累计 |
| P18 跨 scope 同物理对象 | 各 scope 独立 reclaimed=0；合并 scope allocated 1.25MiB < attributed 2.25MiB |
| P19 不可访问子目录 | errors=1，files=0，confidence=unknown，不静默计入 |
| P20 扫描后身份改变 | verify/move 均返回 `changed`，新替换文件未被触碰 |
| P17 多模块同一候选 | 由 `candidates.rs` 单元测试覆盖（模型层去重）；生产计划/UI 联动尚未完成 |

原始结构化观测写入 `evidence/release-experiments.json`。值得注意的保守边界：
APFS 最后一个 clone 与部分修改 clone 在当前内核/clone 标志下可能仍报告共享，
执行层保持 freed=0 的保守结果，不会虚报释放；这一点已在文档和证据中明确。

### 1.3 真实扫描覆盖（最终 release run）

| 范围 | 枚举目录 | 观察条目 | 唯一文件对象 | Disk 文件/目录 | 权限拒绝 | 排除 | 状态 |
|---|---:|---:|---:|---:|---:|---:|---|
| 真实 HOME | 378,398 | 2,504,973 | 2,382,936 | 2,382,959 / 378,397 | 3 | 0 | partial（权限拒绝） |
| 真实内部磁盘 `/` | 744,007 | 3,469,980 | 3,293,798 | 3,293,863 / 743,997 | 289 | 1 | partial（权限拒绝） |

- 默认范围是启动内部卷 `/`（mounted startup volume；APFS firmlink 下含用户数据），
  不是仅扫描 HOME。
- 外接/网络/系统辅助卷按 `scope.rs` 规则跳过，不冒充已扫描；未升级/无权限目录
  如实进入 `permissionDenied` / partial。
- 该运行环境有系统保护目录与 289 个不可访问目录（真实整盘），不能宣称覆盖完整。

## 2. 仍未完成的反向覆盖与未分类空间

- 当前真实证据已包含目录/文件/唯一物理对象计数、partial 原因与每模块输出计数，
  但**没有生成**真实 Top100 目录/文件/未分类目录/未分类空间清单，也没有
  独立的原生参考实现对真实磁盘逐字段对账（仅既有夹具/合成测试）。
- 因此 AF-045/AF-046/AF-047 保持 PARTIAL/NOT_EXECUTED；本报告不把“没有发现
  异常”写成已对账通过。
- Batch B 输入只能基于已测模块输出（Dev 1306 项目；Smart 376–380 项；Large
  33–68；Dupes 9–14 组；Apps 由应用模块发现）做有限估计；未分类空间与真实规则
  价值排序缺少 Top100 反向清单，仍需后续执行（不得虚构数字）。

## 3. 空间对账口径

现有 `AccountingSummary` 字段语义在 `accounting.rs` 中定义为单一真相源：
`logical_bytes`（逻辑长度）、`attributed_bytes`（按路径重复计数）、
`allocated_bytes`（同 scope 物理去重）、`shared_bytes`、`unknown_bytes`、
`eligible_bytes`/`recommended_bytes`（业务层填充）、
`estimated_reclaimable_bytes`、`quarantined_bytes`、
`observed_free_space_delta_bytes`、`confidence`。

- 可相加：同 scope/同 volume 的 `allocated_bytes` 物理去重总量、各互斥目录项；
  `attributed_bytes` 不可与 `allocated_bytes` 混加；`eligible`/`recommended`/
  `selected`/`estimated_reclaimable` 是不同语义集合，不能互相替代。
- 真实 HOME/内部磁盘的全局 `eligible/recommended/selected` 尚无业务 adapter
  汇总，因此本轮不提供伪造的全局可选/推荐数字；已在证据中明确为 `unknown/not_executed`。
