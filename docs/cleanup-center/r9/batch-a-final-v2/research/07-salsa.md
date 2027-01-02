# 07 salsa：增量计算（Input / tracked fn / memo / revision / backdating）机制研究

- 研究对象：`salsa-rs/salsa`，固定提交 `18f1f7c12bd9f9b87f19abc02958943ada377d1e`（`git log -1`: `18f1f7c 2027-01-01`，`Cargo.toml:3` 版本 `0.29.0`）
- 本地只读源码：`/private/tmp/muxlayer-r9-a3-src/salsa`（下文 `src/...`、`tests/...` 均相对此目录）
- 许可证：MIT 或 Apache-2.0 双许可（`LICENSE-MIT:1-3`、`LICENSE-APACHE:1-5`）
- 研究方法：仅阅读源码、测试、文档注释；**未构建、未运行、未执行仓库脚本**。所有结论为静态源码事实。
- 注：MuxLayer 的 `src-tauri/src/cleanup/unified.rs` 在本次研究期间存在并行修改，MuxLayer 侧行号以本次读取快照为准，符号名为准。
- MuxLayer 对照源码：`crates/muxlayer-index/src/incremental.rs`、`crates/muxlayer-index/src/sync.rs`、`src-tauri/src/cleanup/unified.rs`、`crates/muxlayer-cleanup/src/scan.rs`、`crates/muxlayer-index/src/schema.rs`、`docs/cleanup-center/r9/batch-a12-final/issue-and-review-register.md`

## 结论

1. **不需要引入完整 Salsa**。Salsa 解决的是“大量细粒度输入 + 派生查询 + 频繁改写 + 并发按需计算”的通用增量计算问题（编译器/IDE 场景），代价是运行时、claim/cancel、依赖图、环、持久化边、逐 memo 元数据。MuxLayer 的依赖形状很浅（持久文件索引 → 5 个业务模块；项目级分析 → 1000 量级项目），且真相源已在 SQLite。
2. Salsa 中真正值得借的只有 5 个概念：
   - **全局 revision + 每输入字段 revision**（写输入单调递增；读依赖记录到具体 `(field, id)`）；
   - **changed_at / verified_at 双时间戳 + durability 快速校验**；
   - **Red-Green 验证**：先浅校验（durability 水位），失败再深校验已记录的依赖边；
   - **backdating**：重算后若输出值相等，把 `changed_at` 回拨到旧值，下游不失效；
   - **持久化“输入 + 带验证时间的 memo”**，恢复后按 revision 重新验证，而不是重放依赖图。
3. 对“单文件变化只影响一个项目”：Salsa 里靠**依赖边界建模**——项目查询只能依赖自己的项目输入字段/文件输入字段，不能依赖全局文件列表；MuxLayer 里靠**路径→项目最长前缀归属 + 按文件身份（inode/clone 共享）展开到多个项目**，并且不把全局聚合（Disk/Dupes/Smart）混进项目级结论。
4. 对“输出未变化不传播”：Salsa 仍需重算一次受影响查询，再用 `values_equal` 比较；相等且满足 `can_backdate` 时才回拨 `changed_at`。MuxLayer 可以更省：在目录 diff 与模块结果两层加“输出指纹”比较，相同则不 bump 模块内容 revision（同时修正当前 `entries_updated` 在 `same_object` 之前就自增的问题，见 `incremental.rs:1217,1226,1255`）。
5. 推荐轻量显式方案（详见末节）：`RevisionStamp` + `ChangeSet` 派生 `AffectedProjects` + `ProjectFingerprint` + `ModuleRevision{input_fp, output_hash}` + 有界 project cache；不建通用依赖图，不做自动依赖捕获。

## 对比表

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
|---|---|---|---|---|---|---|---|---|---|
| salsa | 18f1f7c12bd9f9b87f19abc02958943ada377d1e | MIT/Apache-2.0 | `src/revision.rs:15-19,47`; `src/input/setter.rs:35-53`; `src/input.rs:176-207`; `src/runtime.rs:186-209,252-259`; `src/storage.rs:217-247,307-309` | `Revision`、`AtomicRevision`、`SetterImpl::new`、`Input::IngredientImpl::set_field`、`Runtime::new_revision/report_tracked_write` | 输入只能经 `&mut db` setter 修改：先 `zalsa_mut()` 取消其它 reader 并等待 drop，再 `new_revision` 全局递增；字段写 `revisions[field]=current`，按 durability 更新 `revisions[1..=d]` 水位；`set_field` 不比较旧值，写入即视为变化 | 全局 revision，单次写入使所有低 durability memo 进入校验；写入等待所有 snapshot 释放（同线程持两个 handle 可死锁）；setter 写相同值也会标记变更；每个字段都存 revision/durability | scope 级 `active_generation` + `index_generations`；配置/保护 `configuration_revision`/`protection_revision`（R9-095）；`ChangeSet.previous_generation/new_generation`（`incremental.rs:50-66`）；无字段级 revision | 调整：保留 scope generation + 模块 revision；新增 per-scope 内容 revision / per-project 输入指纹；仅在值实际变化时 bump；不引入字段级 revision 数组 | 静态源码核对；对照 `incremental_test` accounting/ChangeSet 场景与 `cleanup_r9_a12_incremental_test` |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/function/memo.rs:86,177-184`; `src/zalsa_local.rs:301-338,430-452,791-830`; `src/active_query.rs:24-40,107-162`; `src/function.rs:95` | `Memo<C>`、`MemoHeader`、`QueryRevisions`、`QueryOriginRef`、`ActiveQuery::add_read/add_read_simple`、`ZalsaLocal::report_tracked_read` | 查询执行时把每个读取的 `(DatabaseKeyIndex, durability, changed_at)` 记到 active query；完成时生成 `changed_at=max(输入)`、`durability=min(输入)`、依赖边集合（Derived/DerivedUntracked/Assigned）；Memo 保存输出 + `verified_at` + `revisions` | 依赖只在 active query 内记录；输出相等比较需要 `values_equal`（默认要求可比较）；边按 memo 存储；untracked 读取单独标 `DerivedUntracked`；`NEVER_CHANGE` 依赖在非 persistence 构建下不记录边（仅靠 durability 校验，`active_query.rs:147-150`） | 无自动依赖捕获；模块按 `ChangeSet` 显式谓词判定（`unified.rs:1893-1987` 的 `changes_affect_large/dupes/smart`）；相关性集中在 `incremental.rs`/`unified.rs` | 拒绝自动依赖捕获与通用 memo 框架；采用“显式变更事实 + 模块谓词”；若将来项目多，再引入项目级显式输入指纹 | 静态源码核对；对照 `tests/expect_reuse_field_x_of_an_input_changes_but_fn_depends_on_field_y.rs:34-64`、`tests/expect_reuse_field_x_of_a_tracked_struct_changes_but_fn_depends_on_field_y.rs:47-85` |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/durability.rs:1-22,60-66`; `src/runtime.rs:204-209`; `src/function/maybe_changed_after.rs:112-124,341-390` | `Durability`（LOW/MEDIUM/HIGH/NEVER_CHANGE）、`Runtime::last_changed_revision`、`MemoHeader::shallow_verify_memo(_cold)`、`shallow_verify_final_memo` | 浅校验：`verified_at == current_revision` 直接命中；否则若 `last_changed_revision(durability) <= verified_at`，说明此后没有该 durability 及以上的输入变化，直接复用并更新 `verified_at`，不遍历依赖 | durability 是全局粗粒度水位；一次低 durability 写会让所有依赖低 durability 的 memo 进入深校验；无法表达“项目 A 低、项目 B 高”这种局部 durability；水位只在写入 durability 字段时更新 | 模块级配置/保护 revision 已做“不相关变更不改版本”；`ChangeSet` 谓词决定模块是否重跑；**无**“按模块输入等级跳过校验”的统一机制；全量重建强制 `truncated=true` | 采用分级思想：把 scope/文件内容、配置、保护、工具环境分为独立 revision/level，浅校验先比较这些水位，未变直接复用；拒绝全局 durability 水位 | 静态源码核对；现有 R9-095 测试 `configuration_change_invalidates_only_affected_modules`；建议补“仅保护规则变化”/“仅工具版本变化”矩阵 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/function/maybe_changed_after.rs:86-135,137-262,295-333,456-530,566-633` | `IngredientImpl::maybe_changed_after`、`maybe_changed_after_cold`、`verify_memo`、`deep_verify_memo`、`deep_verify_edges` | Red-Green：调用方带旧 `verified_at` 询问依赖是否在之后变化。浅校验失败→冷路径 `try_claim`→`verify_memo`；仍不通过则 `deep_verify_edges` 对每条依赖递归 `maybe_changed_after(old_verified_at)`；全部无变化则把 memo 标为已校验；有变化则重新执行查询并比较输出 | 深校验成本与依赖闭包成正比；每次 revision 后首次读取都要走校验链；需 claim/同步表，多线程会阻塞或检测环；memo 不存在直接视为 changed | 模块失效是 O(变更条目) 的谓词判断，没有依赖闭包遍历；粒度粗（模块/项目级）但数据量小；不验证“上游 memo 是否变化”，只按 `ChangeSet` 重算受影响模块 | 采用浅层 Red-Green 思想用于项目/模块：输入指纹→（可选）输出不变→（否则）重算；拒绝为 5 个模块建深层依赖图递归校验 | 静态源码核对；对照 `tests/expect_reuse_field_x_of_a_tracked_struct_changes_but_fn_depends_on_field_y.rs:70-84`（x 变 y 复用） |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/function/execute.rs:75-88`; `src/function/backdate.rs:15-29,33-46,48-59,62-115`; `src/function.rs:95` | `IngredientImpl::execute`、`backdate_if_appropriate`、`MemoHeader::can_backdate/backdate`、`Configuration::values_equal` | 当查询因输入变化重算后，若 `values_equal(old, new)` 为真且满足 `can_backdate`（无 cycle head、非 provisional、新 durability ≥ 旧 durability），把新 memo 的 `changed_at` 设为旧 `changed_at`；下游 `maybe_changed_after` 看到 `changed_at <= revision` 即视为未变；debug 下若旧 `changed_at > 新 changed_at` 触发 backdate violation panic | 仍需执行一次重算才能发现输出相等；不适用于 provisional/环/durability 降级；比较要求输出 Eq；若查询依赖 untracked 外部状态，回拨会掩盖失效并触发 violation（`tests/backdate_untracked_db_field.rs:61-83`） | `diff_directory` 对文件对象计算 `same_object`（`incremental.rs:1240-1255`），仅当不同才记录 `ChangeEntry`；但 `report.entries_updated` 在 1217/1226 已提前自增，导致 706-709 的 `unchanged` 判定对重扫目录失败；模块结果无“相等则回拨” | 采用 backdating 思想：目录 diff 层把 `entries_updated` 也放到 `same_object != Some(true)` 之后；模块层比较输出指纹，相等不 bump 模块内容 revision | 静态源码核对；建议新测试：touch 文件不改变 size/内容相关输出 → 模块 content revision 不变、下游缓存不失效 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/zalsa_local.rs:354-357`; `src/active_query.rs:158-162`; `src/database.rs:93-100`; `tests/backdate_untracked_db_field.rs:61-83` | `Database::report_untracked_read`、`ZalsaLocal::report_untracked_read`、`ActiveQuery::add_untracked_read` | 查询读取 salsa 之外的状态（全局变量、DB 字段、文件系统）时必须显式 `report_untracked_read`：置 `untracked_read=true`、durability=MIN、changed_at=当前 revision；之后查询 origin 变为 `DerivedUntracked`，不可被 evict；若不报告，输入变化时可能不重算或 backdate 掩盖 | 纯约定，编译器不强制；漏报导致静默 stale；在 revision 内多次 untracked 读取不可区分；`backdate_untracked_db_field.rs` 用 should_panic 展示它会触发 backdate 断言 | MuxLayer 模块直接读 SQLite 索引快照/文件系统（如 `fsmeta`），处于“已发布的 generation”；watcher 丢失连续性时强制 full rebuild；没有显式“untracked 读取”登记 | 调整：把外部读取归类为“索引 generation 快照 + 无其他隐式输入”，任何绕过索引的直接 FS 读取必须审计或纳入输入指纹；不照搬 `report_untracked_read` API | 静态源码核对；对照 `tests/backdate_untracked_db_field.rs:61-83`；建议审计 `crates/muxlayer-cleanup` 直接 FS 读取路径 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/input.rs:220-236`; `src/active_query.rs:107-150`; `src/tracked_struct.rs:408-452,561-592,700-735`; `tests/expect_reuse_field_x_of_an_input_changes_but_fn_depends_on_field_y.rs:34-64` | `IngredientImpl::field`、`ActiveQuery::add_read_simple`、`tracked_struct::Value`（字段 revisions） | 读输入字段时以 `DatabaseKeyIndex::new(struct_index.successor(field_index), id)` 记录依赖到具体字段；tracked struct 字段自带 revisions，读 x 的查询不依赖 y；identity 字段变化视为新 tracked struct，普通字段变化原地更新 revision | 字段粒度只存在于同一 key 内；新增/删除 key 需要外部输入（列表）变化才能被消费者察觉；memo 仍按 key 存储，不自动聚合“项目下所有文件” | `ChangeSet` 的 `ChangeEntry` 有 path/kind/change/old_size/new_size/old_allocated/new_allocated/identity 字段（`incremental.rs:32-43`），且 `changed_file_identities` 单独列出共享文件身份；但消费方以“条目路径”做粗粒度判断 | 采用“按事实字段（path/kind/size/identity/marker）记录变更”并让谓词只看相关字段；项目级只映射受影响路径；拒绝为每个文件建 memo 边 | 静态源码核对；`incremental.rs` diff/tests；建议补“仅 mtime 变化”“仅权限变化”“仅 inode 变化”对模块的失效矩阵 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/function/eviction/sieve.rs:153-230`; `src/function/eviction/lru.rs:13-67`; `src/function/eviction/noop.rs:8-16`; `src/function/memo.rs:203-209`; `src/function.rs:384-393`; `tests/sieve.rs:27-65` | `Sieve`、`Lru`、`NoopEviction`、`EvictionPolicy`、`MemoHeader::can_evict_value`、`IngredientImpl::set_capacity` | 每个 tracked fn 可选 eviction policy 与容量；访问记录 use，达到容量时在 revision 边界淘汰并删除 memo value；`can_evict_value` 只允许 `QueryOriginRef::Derived`（Assigned/Untracked 输出不可重建，不淘汰） | 淘汰后下次访问重新执行；不可淘汰 memo 会常驻；SIEVE 有全局 admission 锁/状态页开销；`Id` 带 generation 防止旧槽位误淘汰（`lru.rs:24-29` 注释） | 模块结果按 generation/revision 复用（`rebase_generation`，R9-091/094）；旧快照在新结果安装时释放；R9-096 记录增量二次扫描峰值内存仍上升（旧 Disk/Dev 与新派生并存）；项目级分析无独立有界缓存 | 采用有界 LRU/SIEVE 做**项目级缓存**与项目证据缓存；拒绝淘汰不可重建的共享快照/当前 generation 结果；保持“旧快照仅在发布后释放”的语义 | 静态源码核对；对照 `incremental.rs`/`unified.rs` 发布流程与 R9-096 实测记录；建议压测 1306 项目缓存上限 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/cycle.rs:6-35,55-84`; `src/function.rs:527-534,669-730`; `src/function/maybe_changed_after.rs:536-565,635-690`; `tests/cycle_initial_provisional_read.rs` 等 `tests/cycle_*.rs` | `CycleRecoveryStrategy::{Panic,Fixpoint,FallbackImmediate}`、`CycleHead`、`flatten_cycle_head_dependencies`、`maybe_changed_after_cold_cycle` | 默认 `Panic`；配置 `cycle_fn/cycle_initial` 后按 fixpoint 迭代（最多 `MAX_ITERATIONS=200`），cycle head 负责收敛与展开；provisional memo 不可 backdate；验证时 cycle head 依赖被拍平避免递归；所有 provisional 必须 finalized | 环处理复杂（iteration stamp、cancellation epoch、transfer owner、poison）；未处理环直接 panic；fixpoint 要求输出可比较收敛；复杂环测试很多（`tests/parallel/cycle_*`） | 模块依赖是 DAG：Disk 派生共享 inventory → Large/Dupes/Smart/Developer；项目分析依赖已发布索引；无环 | 拒绝引入 cycle 机制；新增项目/模块依赖时用静态 DAG 约束（类型/阶段顺序）保证无环 | 静态源码核对；对照 `unified.rs` 模块派生顺序与 `tests/cycle_*` 的复杂度 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/storage.rs:209-247,299-315`; `src/runtime.rs:212-236,264-290`; `src/zalsa.rs:81-100,469-489`; `src/function/sync.rs:104-200`; `src/runtime/dependency_graph.rs:105-130`; `tests/parallel/main.rs:5-40` | `Storage::cancel_others`、`CancellationFlag`、`ZalsaLocal::unwind_if_revision_cancelled`、`SyncTable::try_claim/would_detect_cycle`、`DependencyGraph::depends_on` | 读并发通过 `&db` clone snapshot；写要求 `&mut`，先置取消标志并等待所有 clone drop，再 bump cancellation count/revision；worker 在安全检查点 `unwind_if_revision_cancelled` 以 panic 展开；并发同 key 查询走 claim/wait；等待可能形成线程环时用 dependency graph 检测并报告 cycle | 取消用 panic 展开（要求 `UnwindSafe`）；写与 reader 共存有死锁风险（`storage.rs:213-215` 注释：同线程两个 handle 可能死锁）；claim 表/依赖图/transfer owner 状态机复杂；`cancellation_count` 溢出才新 revision | 单写者：`IndexDb` 在 `Mutex` 后；`AtomicBool` cancel 标志在 `sync` 循环检查；结果发布用 `CleanupShared::publication_lock`，锁内校验 generation+revision（R9-094）且不执行扫描/外部进程；SQLite WAL 支持读 | 调整：沿用“取消标志 + 提交前校验 generation/revision”的显式协议；不采用 panic 取消与多线程 claim；若未来并行项目分析，只让 worker 持有只读快照/本地数据，writer 用发布锁等待 | 静态源码核对；对照 `tests/parallel/*` 与 `tests/cancellation-event-panic.rs:44-52`；MuxLayer 发布锁/取消路径回归 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/function.rs:505-521,604-660,777-930`; `src/function/memo.rs:370-481`; `tests/persistence.rs:1-60,540-575`; `tests/persistence_stale_interned.rs:1-92`; `tests/persistence_never_change.rs:17-23` | `persist` feature、`collect_minimum_serialized_edges`、`MemoHeader` 序列化（`verified_at/changed_at/verified_final/durability/origin`）、`restore_into_a_later_revision` | 持久化输入值与 memo（输出 + 验证时间 + revision + durability + 依赖边）；不可持久化依赖会被拍平成最小输入边集合（`collect_minimum_serialized_edges`）；恢复后 memo 仍按当前 revision 校验；被 GC 的 interned key 或未持久化的中间 key 会强制重算（`persistence_stale_interned.rs`）；`NEVER_CHANGE` 依赖必须可持久化（否则 panic） | 依赖边会显著膨胀序列化体积；所有被持久化查询的输入必须 `persist`；恢复语义依赖 revision 精确对齐；未持久化中间查询的 memo 丢失；性能/内存开销仅对 persist 查询 | SQLite 索引是持久真相源；业务模块结果主要在内存/前端 store 缓存，通过 generation+revision 复用；没有“持久化失败可恢复的 memo 依赖图”；`index_projects`（`schema.rs:183-191`）只存项目根/标记元数据 | 采用“持久化输入 + 轻量验证键（input_fingerprint + output_hash + revision）”，拒绝持久化完整依赖边；模块缓存可放在 SQLite 派生表或内存，按 fingerprint 校验 | 静态源码核对；对照 MuxLayer SQLite 索引持久化与 generation 恢复测试 |
| salsa | 18f1f7c | MIT/Apache-2.0 | `src/tracked_struct.rs:82-92,408-452,561-592,700-735`; `tests/expect_reuse_field_x_of_a_tracked_struct_changes_but_fn_depends_on_field_y.rs:1-5,47-85`; `tests/tracked-struct-unchanged-in-new-rev.rs` | `tracked_struct::Value`、`new_revisions/update_fields`、identity 字段与普通字段区分 | tracked struct 由产生它的查询拥有：identity 字段变化→视为新实体；普通 `#[tracked]` 字段原地更新 revision；未再产生的旧 tracked struct 在本 query 完成后丢弃（stale outputs）；依赖其字段的查询只按字段 revision 决定是否重算 | 身份复用与 disambiguator 规则复杂；旧 tracked struct 失效会级联；跨 revision 引用需要生命周期/数据库借用约束；不适合作为外部持久实体主键 | 项目实体是稳定的 `index_projects` 行（root_dir_id/路径），文件对象按 identity 去重；`ChangeEntry.identity` 与 `changed_file_identities` 是身份事实；项目重算以路径/身份为键 | 采用“稳定 key（项目根路径/目录 identity/文件 identity）+ 字段事实”建模；拒绝 tracked struct 式自动所有权/身份重建语义 | 静态源码核对；对照 `schema.rs:183-191` 与 `incremental.rs` identity 字段；建议补项目根替换（同路径新 inode）用例 |

## 关键问题回答

### Q1. 如何判断单个文件变化只影响一个项目？

**Salsa 的答案：依赖边决定影响面，而不是路径规则。**

- 依赖记录到具体的 `DatabaseKeyIndex`：输入字段是 `(struct_index.successor(field_index), id)`（`src/input.rs:223-236`）；项目查询若只读取“本项目”的输入（项目根输入、项目文件列表输入、项目内文件输入字段），就不会记录其它项目文件或全局文件列表的边。
- 项目查询的 memo 只持有自己的边集合。文件变化后全局 revision 递增，但调用项目 A 时：
  1. `maybe_changed_after` 先做浅校验（`maybe_changed_after.rs:112-124`）——若 A 的 durability 足够高且全局水位未越过，直接复用；
  2. 否则 `deep_verify_memo` 只遍历 A 的边（`maybe_changed_after.rs:456-530`），每条边递归 `maybe_changed_after(A.verified_at)`；A 的文件都没变→全部 unchanged→更新 A 的 `verified_at`，**不执行**；
  3. 只有包含该文件的 B 的边命中 `changed`，B 重算。
- **不能**让任何项目查询依赖全局 `all_files`/全局 marker 列表；否则一个文件变化就会把所有项目标脏。项目成员变化（新增/删除 marker、文件跨项目移动）必须作为相应项目输入字段的变化显式记录。
- 文件被多个项目共享时（硬链接/克隆/符号链接），Salsa 里同一个输入 key 被多个项目依赖，自然会影响多个项目——这是正确语义，不是泄漏。
- **MuxLayer 对应**：项目从 `index_projects`（`schema.rs:183-191`）与 marker 扫描（`cleanup/src/scan.rs:455-520` 的 `find_markers`/项目发现）得到；对每个 `ChangeEntry` 用**最长项目根前缀**归属到项目；同时用 `changed_file_identities` 把同一 inode/clone 对象的变更展开到所有引用它的项目（硬链接可能跨项目）；跨项目 rename 同时影响旧/新项目；`ChangeSet.truncated`/`fresh_instance` 时不做精确归属，退化全量。全局聚合（Disk/Dupes/Smart）本来就依赖全集，不属于“一个项目”的查询，应保持独立模块，不要混入项目级查询。

### Q2. 如何避免“输入变了但输出没变”继续向下游传播？

- Salsa 的做法（backdating）：受影响查询**仍会重算一次**；`execute` 后在 `src/function/execute.rs:75-88` 调用 `backdate_if_appropriate`；`values_equal`（`src/function.rs:95`）相等且 `can_backdate` 满足时，`revisions.changed_at` 回拨为旧 memo 的 `changed_at`（`src/function/backdate.rs:48-59`）。下游校验只比较 `changed_at > revision`，因此看到未变。
- 约束：
  - 只对非 provisional、无 cycle head、且 durability 没有降级的 memo 生效（`backdate.rs:33-46`）；
  - 若旧 `changed_at` 比新 `changed_at` 还新（典型：分支依赖 untracked 状态）会触发 backdate violation（debug panic / release warn，`backdate.rs:50-59,62-115`；`tests/backdate_untracked_db_field.rs:61-83`）；
  - 无法省掉重算本身，只省下游传播。
- MuxLayer 对应：
  - 目录层已有 `same_object` 比较（`incremental.rs:1240-1255`），但 `report.entries_updated` 在 1217/1226 先自增；应把它也放到“事实确实变化”分支，使 `unchanged`（`incremental.rs:706-709`）能识别重扫无变化目录，避免无意义 accounting 全量重算；
  - 模块层建议记录 `content_revision` 与 `output_hash`（或稳定的候选集合指纹）；受影响重算后若输出哈希相同，不 bump `content_revision`，下游（前端 store、依赖该模块的视图）继续复用；
  - `ChangeSet` 只记录字段确实变化的条目（现状），不要为 mtime-only/权限-only 变化触发与内容无关的模块（例如 Dupes 内容哈希）重算。

### Q3. 持久文件索引 + 计算缓存如何结合？

- Salsa 的持久化模型（`persist` feature）：序列化输入 + memo（输出、`verified_at`、`changed_at`、durability、`verified_final`、origin/依赖边）；`collect_minimum_serialized_edges` 会把不可持久化依赖拍平成最小输入边（`src/function.rs:505-521,635-660`）；反序列化后仍走正常的 revision 校验（`tests/persistence.rs:540-575`、`tests/persistence_stale_interned.rs:1-92`）。前提是所有被依赖的输入可持久化，否则 panic（`tests/persistence_never_change.rs:17-29`）。
- 直接套到 MuxLayer 的问题：
  - 文件索引有百万级行（记录中真实 HOME 约 5.8M 行 / 内部磁盘 3.29M 文件），若每文件做成 Salsa 输入 + 每个模块查询记录每行边，memo/edges 体积与校验开销都会失控；
  - MuxLayer 已经在 SQLite 持久化了文件与目录索引、项目标记表、generation、accounting 摘要、geometry 数据；模块结果也是可重算的派生值。
- 推荐结合方式：
  1. **持久真相源**：SQLite 索引（文件/目录/项目/accounting）保持唯一权威；每个 scope 有 `generation` 与内容摘要（如 `content_revision` 或每模块输入 revision）。
  2. **持久计算缓存（可选）**：按 `(scope, module_key, input_fingerprint)` 存 `{output_ref/output_hash, content_revision, computed_at}`；`input_fingerprint` 由“影响该模块的 ChangeSet 摘要 + 配置/保护/工具 revision + 引用到的项目/目录版本”计算。启动/同步时只需重算 fingerprint 并比较，不重放依赖边。
  3. 若使用 Salsa 只用于项目级计算（1000 量级项目），把“项目输入”做成粗粒度 input（项目 marker 集 + 项目相关文件事实摘要），不要把每个文件行都做成带边的输入。
  4. 输入变化与持久缓存版本必须单调：恢复后 revision 不能回退（`restore_into_a_later_revision` 测试的是 salsa 的处理；MuxLayer 用 generation 单调递增 + 持久 `content_revision`）。

### Q4. 是否需要完整的 Salsa？

**不需要。** 理由（按证据）：

| 维度 | 完整 Salsa | MuxLayer 现状 / 需求 |
|---|---|---|
| 查询数量与形态 | 任意多层查询图、环、accumulator、tracked struct | 1 个持久索引 + 5 个业务模块 + 项目级分析；DAG、深度浅 |
| 输入规模 | 适合中等规模细粒度输入 + 频繁改写 | 百万级文件行，变化稀疏；逐行建 Salsa 输入/边成本高 |
| 失效判断 | 自动依赖捕获 + Red-Green 深校验 | `ChangeSet` 已提供精确变更事实，谓词直接判定 |
| 并发模型 | claim/wait/transfer/cancel + dependency graph | 单写者（SQLite mutex）+ 发布锁 `publication_lock` + `AtomicBool` 取消 |
| 持久化 | persist 输入 + memo + 依赖边 | SQLite 已是持久真相源，只需轻量 fingerprint/输出哈希 |
| 复杂度预算 | 约 2 万行核心（`src/*.rs` 统计 21,211 行） | 只借 5 个概念即可，避免引入大量状态机与环/取消语义 |

如果未来项目分析扩展到“项目间依赖图”（monorepo workspace 引用、跨项目缓存共享），可在**项目级**（1000 量级节点、每个项目少量字段）单独引入一个约几百行的显式依赖表/版本戳实现；仍不需要通用 Salsa。

### Q5. 显式依赖表 vs Salsa 的成本差异

| 维度 | 显式依赖表 / 显式失效 | Salsa |
|---|---|---|
| 依赖登记 | 手写；每个派生结果声明依赖哪些输入 key/指纹 | 自动：query 执行期间 `report_tracked_read` 记录每个读取字段 |
| 单文件变更成本 | 若建反向索引：O(受影响结果)；仅用路径→项目归属：O(变更条目 + 命中项目) | O(受影响 memo 的依赖闭包) + claim/校验；浅校验可 O(1) 跳过高 durability 查询 |
| 输出相等回拨 | 需显式实现 `output_hash`/相等比较 | 内置 `values_equal` + `backdate_if_changed_at`（仍需重算一次） |
| 内存 | 只存实际需要的映射与缓存；MuxLayer 可只存项目级 | 每个 memo 至少 `verified_at`+`changed_at`+durability+origin；每条依赖 `QueryEdge`（`src/zalsa_local.rs:791-830`）；输入每字段 revisions/durabilities |
| 持久化 | 自己定 key；通常只存 fingerprint/output | 输入与 memo 含边序列化，非 persist 依赖需拍平；约束多 |
| 并发/取消 | 自定（MuxLayer：单写者 + 发布锁 + 取消标志） | 内建 snapshot/claim/cancel，但取消用 panic、写等待读者、死锁与 transfer owner 状态复杂 |
| 环 | 结构上要求 DAG；可显式报错 | 默认 panic；可选 fixpoint 迭代（最多 200 轮） |
| 错误模式 | 漏声明依赖 → 静默 stale（需测试/审计） | 漏报 untracked 读 → backdate violation（debug panic）或 stale；自动捕获减少漏边 |
| 实现/维护成本 | 几十到几百行 + 测试 | 引入完整运行时/过程宏/持久化约束；Salsa 仓库核心约 2.1 万行 |

**结论**：MuxLayer 的“结果数少、输入大而稀疏、单写者”形态下，显式方案的 O(变更) 成本更低、状态更少、可验证性更好；Salsa 的自动捕获在“大量查询 + 大量派生关系 + 复杂并发”时才回本。风险点（显式方案漏边）用测试矩阵与“fresh/truncated 保守回退”覆盖。

### Q6. 推荐的轻量显式方案

建议数据形状（沿用现有 `incremental.rs`/`unified.rs`，不建通用图）：

```rust
struct RevisionStamp {
    scope_generation: i64,       // 现有 index generation
    config_revision: u64,        // 现有模块配置 revision（R9-095）
    protection_revision: u64,    // 现有保护 revision
    scanner_revision: u32,       // SCANNER_VERSION / 工具环境
}

struct ChangeFacts {
    added: Vec<ChangeEntry>,
    removed: Vec<ChangeEntry>,
    updated: Vec<ChangeEntry>,
    changed_directories: Vec<PathBuf>,
    changed_file_identities: Vec<String>, // 硬链接/clone 共享身份
    invalidated_subtrees: Vec<PathBuf>,
    fresh_instance: bool,        // 全量重建/连续性丢失：删除集合不可依赖
    truncated: bool,             // 列表有界截断
}

struct ProjectKey { root: PathBuf, root_dir_id: i64 } // 项目根，最长前缀归属
struct ProjectInput {
    markers_hash: u64,           // marker 集（Cargo.toml/package.json/.git 等）
    relevant_files_fp: u64,      // 项目内受影响文件事实指纹
}
struct Memo<T> {
    value: T,
    input_fp: u64,
    changed_at: u64,             // 内容变化 revision
    verified_at: i64,            // 最近一次编译/验证的 scope_generation
}
```

流程：

1. **输入**：索引同步产生 `ChangeSet`；加 `fresh_instance`（全量重建、root/卷身份变化、事件丢失）与 `truncated` 分离。
2. **归属**：`changed path → 最长项目根`；`changed_file_identities → 所有引用该 inode 的路径/项目`；跨项目移动同时影响两端；`fresh_instance` 或 `truncated` 时项目集合退化为全部。
3. **浅校验**：模块先比较 `RevisionStamp`（config/protection/tool/scope 内容 revision）；未变直接复用（对应 Salsa shallow verify）。
4. **深校验（项目级，可选）**：只有受影响项目重算 `ProjectInput`；若 `input_fp` 与缓存相同，复用旧 `ProjectAnalysis`（避免无意义重算）。不需要递归边——项目输入由路径/身份和 marker 直接计算。
5. **输出相等回拨**：模块重算后计算 `output_hash`（例如排序候选 ID 集/关键计数字段哈希）；与旧值相同则不 bump 模块 `content_revision`，并回写 `changed_at = old`；同时保留 backdate violation 式断言：不允许 `changed_at` 回退超过旧值，遇到 untracked 源（直接 FS 读取）必须显式记录或使指纹失效。
6. **持久化**：SQLite 存索引（真相）+ 可选 `derived_cache(scope, module_key, input_fp, output_hash, content_revision)`；启动时重算 fingerprint 校验；不持久化依赖边。
7. **保守回退**：`fresh_instance`、`truncated`、`ChangeSet` 合并超限、`requires_full_rescan` → 清空受影响模块缓存并全量重算（现有行为保留）。

## 验证与证据边界

- 已确认（静态源码）：Salsa 的 revision/setter、shallow/deep verify、backdating、durability、eviction、cycle、并发/取消、persistence 机制与对应 file:line；MuxLayer 现有 ChangeSet/谓词/accounting 行为与 `entries_updated` 自增位置（`incremental.rs:1217,1226,1255`）。
- 未验证（需 runtime/基准）：MuxLayer 引入 `fresh_instance` 与 `entries_updated` 门控后的真实性能收益；项目级显式指纹在 1306 项目/数百万文件上的最坏耗时；输出哈希比较的成本是否低于重算。
- 现有测试证据：`tests/expect_reuse_field_x_of_an_input_changes_but_fn_depends_on_field_y.rs:34-64`、`tests/expect_reuse_field_x_of_a_tracked_struct_changes_but_fn_depends_on_field_y.rs:47-85`、`tests/backdate_untracked_db_field.rs:61-83`、`tests/input_setter_preserves_durability.rs:18-36`、`tests/sieve.rs:27-65`、`tests/persistence.rs`、`tests/parallel/*`；MuxLayer `incremental_test` 26 场景与 `cleanup_r9_a12_incremental_test`（R9-091/094/095）。
