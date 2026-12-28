# R1 准备度评估（R1 Readiness）

## 1. 结论

- `R1_IMPLEMENTATION_READINESS = READY`：设计、决策、范围、安全模型、契约、数据模型、UI 规格、R1 任务（T0–T17 覆盖 25 项范围）、真实验收方案与负控矩阵齐备；**可在用户授权后直接进入 R1 实施**。
- `PRODUCT_IMPLEMENTATION = NOT_STARTED`：R1 产品代码未开始（本轮禁止修改正式源码/依赖/构建配置）。
- 唯一交接条件：R1 T0/T1 为基线核对 + 私有模块声明 + 前置验证；无待确认产品决策。

## 2. R1 真实可用功能目标（用户可感知）

1. 清理中心独立一级入口（仅 R1 已实现页面，无占位）。
2. 配置多个开发根；扫描发现项目；项目列表/搜索/排序/筛选/占用构成/详情；多项目批量选择（隐藏已选可见可取消、半选、受保护不可绕过、底栏）。
3. Rust 项目/Workspace/自定义 target/build-dir/多 Profile 识别与占用统计；**经校验 incremental 缓存安全直接清理**；共享 target/候选二进制/未知文件/构建中/状态未知/全部受保护/空 正确展示与阻止。
4. Git Worktree 按仓库分组只读分析（状态/占用/三级合并证据/活跃任务/保护）+ 构建产物清理（不影响本体/源码/分支/注册/受保护文件）；`.env` 等永久保护阻止移除且无隔离绕过。
5. 基础磁盘占用（开发根下项目/Worktree 汇总与清理入口跳转）；历史列表/详情；设置（保护规则/开发根/排除/保留期/并发/权限说明）。
6. 统一计划快照/确认/执行前复核只缩小/结果/历史/列表刷新；真实空间统计诚实（直接删除释放、观察卷变化仅对照、跳过/失败不计、不可访问不计 0）。

## 3. 后置/不做（R1）

- 智能清理（R4）；应用卸载（R3）；隔离区 UI/恢复（后续阶段，R1 不展示空入口）；Worktree 移除/失效注册记录清理/删除分支（R2/延后）；Rust 精细清理（fingerprint/旧工具链/完整/容量，R2 验证后）；全盘磁盘/大文件/重复文件（R5）；启动项（R6）；MCP（暂缓）；多生态清理（R2+）；任何占位/Coming Soon（D10）。

## 4. 未解决产品决策

**无**。D1–D12 全部收敛（`decisions.md`）。R1 内若出现新决策需求列入开放问题，不阻塞启动（均有推荐默认）。

## 5. 必须先验证的技术风险（T1–T5；失败 → 缩小范围/重新评审，禁止降低安全标准）

| ID | 需验证 | 通过条件 | 失败处理 |
| --- | --- | --- | --- |
| T1 | Cargo `.cargo-lock` 在验证的 Cargo 版本、`build/check/test`、debug/release/custom profile、自定义 build-dir 的持有行为 | 构建中非阻塞 flock EWOULDBLOCK；结束可获取；记录版本；未验证子命令/版本不开放 | 未验证命令/版本标 Unknown 并阻止；必要缩减 R1 清理范围并评审 |
| T2 | `incremental/<unit>` 真实文件结构（未知/符号链接） | 结构白名单来自真实构建产物；symlink/未知整单元保留 | 调整白名单或 R1 不提供 incremental 清理 |
| T3 | 持锁删除 + 并发构建互斥 + 重新构建 | 删除期间持锁；并发 build 等待/不破坏；清理后 `cargo build` 成功 | 无法证明互斥 → 停止 R1 清理并评审 |
| T4 | 自定义 target/build-dir、workspace、多 profile、旧版字段缺失 | `cargo metadata` 发现一致；缺失回退 Unknown | 明确能力边界/保守阻止 |
| T5 | 计划后目录/文件替换（TOCTOU） | 身份不符→跳过；不误删 | 修实现或缩小范围 |

此外 R1 任务 T0 需重新核对最新 HEAD（`81978df`）的接入点（命令注册、迁移、路由、导航），不直接沿用 R0 审计行号。

## 6. 写正式执行代码前必须完成的安全验证

1. 先写并跑红：T1–T5 对应测试（锁、结构、互斥、自定义目录、TOCTOU）；未过不得写/发布真实删除逻辑。
2. 负控先锁定：零选择/无效 id/重复执行/过期/受保护/共享 target/未知/构建中/锁缺失·替换/`.env`/未合并/疑似集成/外部未知/权限拒绝/计划后变化/部分失败/取消；任何应保护对象被选中/进入计划/删除 = FAIL。
3. 只读 Git 负控：真实临时仓库验证祖先 vs 内容证据分级、`.env` 永久保护无绕过、`rev-list --all` 陷阱、`GIT_OPTIONAL_LOCKS=0`、不修改仓库配置/不执行 hooks。
4. 私有模块声明测试（D8）+ 依赖 `cargo tree --locked`/`cargo deny check` + 核心 `unsafe` 0 处。
5. 真实临时 Cargo 工程验收（普通/workspace/自定义 target/build-dir/共享/多 Worktree/构建中/未知/候选二进制/未知文件/全保护/空）→ 构建→清理→`cargo build` 成功；未知文件/候选二进制保留；未选项目不受影响。

## 7. 剩余风险与交接入口

- 技术风险：Cargo 锁版本/子命令（O1）、增量结构（O2）、TOCTOU/并发（O3）、旧版 metadata（O4）、Worktree 内容证据（O5，已降疑似）、hooks 隔离（O6，R2）、外部 Agent 不可知（O7）、TCC/容器/getattrlist（O8，R3/R5）、性能（O11）、WKWebView（O15）。
- 实施入口：`../cleanup-center-r0/roadmap/r1-implementation-tasks.md`（T0–T17，含文件/类型/接口/测试/验收/风险/完成条件）；门禁 `../cleanup-center-r0/roadmap/phase-gates.md` §3；真实验收 `validation/real-world-acceptance.md`；负控 `validation/negative-controls.md`；原型 R1 模式：`../cleanup-center-r0/design/prototype/index.html?mode=r1`。
- R0.1 结束后等待用户评审，不自动进入 R1。