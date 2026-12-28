# 安全设计修正（Security Corrections）

> 权威文档：`../cleanup-center-r0/security/protection-policy.md`、`worktree-safety.md`、`cleanup-risk-matrix.md`、`filesystem-safety.md`、`permissions.md`、`threat-model.md`、`application-ownership.md`（均已按 R0.1 修订）；`decisions.md` D3/D4/D7/D9/D11/D12；R1 执行细节见 `product/rust-cleanup.md` §4 与 `architecture/cleanup-execution.md`。

## 1. 已修正的 R0 矛盾

| 矛盾 | R0 旧设计 | R0.1 修正 | 证据/测试 |
| --- | --- | --- | --- |
| `.env`/ignored 永久保护 vs Worktree「先隔离后移除」 | 允许隔离 ignored 文件后移除整个 Worktree | **废除**；受保护 ignored → 永久阻止移除；不移动/复制/删除/隔离；无隔离绕过入口；可查看位置/仅清理构建产物/重新检查；处理后重新扫描 | RED-DOTENV-BYPASS 已复现→修复；`WT-03/05/11`、`NEG-07`；对比图 3 |
| Worktree 6 级集成同权 | SameCommit/Ancestor/NoAddedChanges/TreesMatch/MergeAddsNothing/PatchIdMatch 同级视为已集成、可移除 | **三级**：明确已集成=提交祖先关系（base 确认）；疑似已集成=patch-id/squash/tree/merge-tree/diff-tree/cherry（仅人工审查、不默认移除、不提供移除按钮）；未集成/无法确认=阻止 | `WT-04/05/06`、`NEG-07`；文档 `product/git-worktree-cleanup.md` §3 |
| A 类默认直接删除的边界 | 日志/临时文件/旧指纹/旧 build/deps 列为 A 直接删除；A 类视为足够 | **D3**：A 只是推荐资格；必须同时 归属确认+可再生+保护未命中+无运行冲突+无共享误删+无未知用户文件；R1 仅经校验 Rust incremental 直接删除；未知/个人/共享/配置/无法确认不因旧成 A；`.fingerprint`/`deps`/`build`/`doc` R1 仅统计 | `RUST-02/11/13`、`NEG-08`；`security/cleanup-risk-matrix.md` 修订 |
| `$TMPDIR`/30 天日志默认清理 | 智能清理 R1 默认勾选旧 `$TMPDIR` 文件与 `~/Library/Logs` 过期日志（仅按时间） | R1 不交付；R4 保守识别：未确认归属不默认、不递归整目录、不得仅按时间/路径/文件名判安全；不把整个 `~/Library/Logs` 或 `$TMPDIR` 视为可清理区域 | 文档 `product/smart-cleanup.md`；`security/protection-policy.md`；R4 阶段验证 |
| Rust 锁「检查后释放再删」 | 对 `.cargo-lock` flock 获取成功→释放→清理；未覆盖锁缺失/替换/版本 | **持锁协议**：执行前重新验证 metadata+身份；按 profile `flock(LOCK_EX\|LOCK_NB)` 并**持续持有至删除完成**；锁缺失/变化/被替换/未验证子命令或版本/共享 target/构建中 → 阻止/跳过（Unknown 保守）；不允许「检查一次释放再删」；非 Cargo 构建不可推断；证据等级标注；R1 前置 T1–T5 验证 | `product/rust-cleanup.md` §4；R0 V2 实测（`RUNTIME_VERIFIED`）+ 待验证 `UNKNOWN`；R1 任务 T3/T11 |
| 直接删除 vs 恢复承诺 | 通用「隔离区可恢复」与 A/B 直接删除混用；Worktree 组合依赖隔离 | D3 明确：直接删除 A 不可恢复（确认弹窗明示）；隔离区（后续阶段）可恢复且未释放；R1 无隔离流程；Worktree 移除（R2）不承诺目录恢复，保留分支；不承诺不存在的原子回滚 | `architecture/recovery-design.md` 修订；`results` 用例 |
| 隐藏选择/全选绕过/计划扩大 | 未明确隐藏已选可见性、零选择后端拒绝、受保护父级绕过 | 隐藏已选在底栏/提示显式展示并可取消；计划含隐藏项；全选/组选仅可清理对象，受保护/构建中/未知/共享禁用；后端二次校验 eligible（伪造 id 拒绝/跳过）；计划快照冻结；复核只跳过/缩小 | `DEV-05/06`、`WT-11`、`APPS-11`、`SMART-03`、`NEG-01/04/05/06` |
| Worktree 活跃任务表述 | 「未发现 MuxLayer 会话」可能被误读为所有任务结束 | 三态：已确认活跃（MuxLayer 管理）→阻止；已确认空闲（仅无已知/可观察任务，**不声称外部已结束**）；外部 Agent 无法观察 → 「无法确认」+确认强提示+复核项需注意；不冒充空闲 | `WT-08`、`WT-07/09` |
| 权限不足统计 | 可能展示 0 或忽略 | 不可访问目录显示「—/无法访问」，不计 0、不计合计、不算已清理；普通用户优先，无 root/Helper/FDA 强制/系统修改（D7） | `SMART-03/04`、`DISK-02`、`NEG-01`；`security/permissions.md` |
| 普通界面术语/错误 | 暴露 inode/flock 或原始错误 | 普通界面自然语言；技术详情折叠；错误用户可理解、不显示堆栈、不吞错 | `NEG-10`；`A11Y-04` |
| 大文件/Downloads 判定 | 旧安装包规则按扩展名/时间；大文件只按大小 | D12：大小/旧/Downloads/DMG·PKG/同名副本/长期未开均不能单独为删除依据；默认不选/不自动；受保护不可选；重复每组保留一份、硬链接不算重复 | `LARGE-01/02`、`DUP-01/02/03`、`NEG-06` |
| 深度卸载默认勾选 | 深度默认 Bundle+缓存/日志/HTTP；Saved State 默认勾选；官方应用可「仅移除本体」次选；运行中可清缓存 | D9：仅默认本体+缓存+日志+HTTP；偏好/容器/Group Containers/支持数据/登录项/辅助/不确定/凭据默认不勾；共享容器禁止；官方应用本体禁用（仅引导官方流程）；运行中全部禁用；取消本体→「清理相关文件」；结果不夸大卸载完成 | `APPS-04/05/07/08/09/10/12/13/14/15` |
| 永久保护优先级 | 保护规则可能被批量/隔离流程绕过 | 保护规则优先级最高（保护>清理规则>批量/勾选/隔离区流程）；只能扩大保护、内置不可删；用户保护即时生效；`.env`/密钥/Agent/系统/共享/未知一律阻止/只读 | `SET-01`、`NEG-05/06/07`、`WT-03` |
| 隔离区恢复冲突 | 可能覆盖或丢失 | 原路径被占用不覆盖、条目保留、错误提示、历史无新增；恢复不产生释放；彻底删除/清空才计释放 | `Q-01/Q-02`、`DUP-03`、`SMART-07` |

## 2. 保护策略（R0.1 定稿摘要）

- 内置不可关闭：系统关键、用户私密（`.env`/密钥/SSH/凭据）、个人数据/照片/聊天/浏览器 Profile/数据库、开发成果（主 Worktree/未提交/未跟踪未经确认/未引用提交/未集成或疑似/候选二进制/未知 target 文件）、AI Agent 数据（D4 永久优先保护）、MuxLayer 自身、应用卸载默认保护（D9）、共享容器/共享 target、云同步/外置卷、无法确认内容。
- 操作策略：A 可再生且确认归属（R1 仅经校验 Rust incremental）可推荐/默认条件满足/批量/计划确认/直接删除不可恢复；C 需确认走隔离（后续阶段）；D 个人数据逐项不批量；E 开发成果仅安全子集（构建产物/明确已集成 R2 移除）；F 永不/只读；未知不展示为可清理。
- 权限：D7 最小权限；D11 核心安全 Rust + 最小 FFI 边界（R1 不默认）；不申请系统敏感权限；不可访问如实展示；不提示关闭系统保护。

## 3. 文件系统与执行安全

- 不依赖字符串路径递归删除：fd 相对 `openat` + `fstat` 核对计划快照 `(dev,ino)`/身份/计数 + `unlinkat` 逐项；任何不一致跳过（`Skipped(Changed)`）；禁止 `remove_dir_all(path)` 直接作用于计划路径。
- 符号链接不跟随；未知文件/非标准目录/symlink 在增量单元内 → 整单元保留；共享 target/候选二进制/`.env`/密钥不入候选。
- 计划快照不可变、10 分钟过期、重复执行拒绝；执行前复核只跳过/缩小；全局同时仅一计划执行；取消后已完成不可回滚（直接删除）/未完成 `Cancelled`；失败/跳过不计释放；观察卷变化仅对照。
- TOCTOU 测试（R1 T5）：计划后重命名/替换/权限变化/新增文件/跨挂载点/大小写不敏感/Unicode/非 UTF-8/超长路径/NUL/`..` 全部安全跳过/拒绝，不 panic、不误删。

## 4. 证据等级与未知处理

- 标注：`RUNTIME_VERIFIED`（R0 V2 flock 本机实测）、`SOURCE_VERIFIED`（R0 审计源码/官方文档）、`INFERRED`、`UNKNOWN`；未验证不写成已具备；未知/无法确认 → 保守阻止/不默认/不批量/不自动。
- 已识别的 `UNKNOWN`/边界：Cargo 旧版/子命令/自定义 build-dir 锁行为；非 Cargo 构建；外部 Agent 活动；容器 metadata/TCC 实测；getattrlist clone-id；APFS 共享精确空间；hooks 隔离验证（R2）；1M 文件性能。

## 5. 安全负控结果

- 原型真实浏览器负控 全部 PASS（`validation/negative-controls.md`）：零选择/重复确认/取消后重放/隐藏选择/分组全选/受保护多入口/`.env` 无绕过/空间一致性/结果历史隔离一致/术语分层。
- R1 安全负控必须落为保留测试（`crates/muxlayer-cleanup/tests/negative_controls.rs` + 前端），任何失败 = 阶段 FAIL；不得降低安全标准绕过前置验证失败。