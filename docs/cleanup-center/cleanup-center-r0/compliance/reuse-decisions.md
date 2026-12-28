# 复用决策（Reuse Decisions）

> 规格要求每个能力给结论之一：`REUSE_EXISTING_MUXLAYER` / `REUSE_DEPENDENCY` / `REUSE_LICENSED_SOURCE` / `REFERENCE_ONLY` / `IMPLEMENT_INDEPENDENTLY` / `DEFER` / `REJECT` / `UNKNOWN`。本章把 `research/comparison-matrix.md` §4 落到具体模块/算法/依赖与理由。

## 1. 能力决策总表

| 能力 | 决策 | 依赖/来源 | 理由（证据） | R 阶段 |
| --- | --- | --- | --- | --- |
| AppState/SQLite/迁移/连接池 | `REUSE_EXISTING_MUXLAYER` | `src-tauri/src/storage/*`、`app/state.rs` | 成熟；新增表 additive（不 bump v12）；复用 `begin_write` | R1 |
| 错误模型/命令注册/事件/bindings | `REUSE_EXISTING_MUXLAYER` | `errors`、`app/events.rs`、tauri-specta | 332 命令/15 事件的既有范式 | R1 |
| 阻塞任务/并发 | `REUSE_EXISTING_MUXLAYER`（+ 新轻量 Manager） | `runtime::db_blocking`、`commands::run_blocking` | 无通用 job 框架；不建通用框架（简单优先） | R1 |
| fsutil（home_dir/atomic_write） | `REUSE_EXISTING_MUXLAYER` | `src-tauri/src/fsutil.rs` | 成熟；`HOME_DIR_UNAVAILABLE` 约定 | R1 |
| 设置/保护/历史存储 | `REUSE_EXISTING_MUXLAYER` SQLite | 新表 `cleanup_*` | 不建第二套 DB | R1 |
| 会话/项目状态（Agent 活动） | `REUSE_EXISTING_MUXLAYER`（只读适配） | `session_host/*` | 只读读取会话/项目路径；不读消息内容；不改 Agent Gateway | R2 |
| 进程/应用信号（只读） | 部分 `REUSE_EXISTING_MUXLAYER`（参考 `tools/process_detect`/network processes）+ 新平台适配 | `objc2`/`lsappinfo` | 不耦合 `muxlayer-network`（避免清理依赖网络） | R2 |
| 截图缓存/剪贴板清理范式 | `REFERENCE_ONLY` | `clipboard` preview→confirm | 借鉴两阶段确认；不直接复用剪贴板逻辑 | R1 |
| apply_history 配置备份 | `REFERENCE_ONLY` | `tools/client_change`+`apply_history` | 仅参考快照/审计；清理不走配置备份 | — |
| UI 组件（Button/Segmented/Tag/Notice/Dialog/Inspector/Toast 等） | `REUSE_EXISTING_MUXLAYER` | `src/components/ui/*`、`layout/*` | 复用并最小扩展（Inspector footer、Dialog wide、Checkbox/Table/Progress 新增公共组件） | R1 |
| i18n/theme/命令面板 | `REUSE_EXISTING_MUXLAYER` | `src/lib/i18n.tsx`、`theme.ts` | 新增 `cleanup` 命名空间 | R1 |
| 扫描器遍历 | `REUSE_DEPENDENCY`（walkdir） | `walkdir = "2"`（锁 2.5.0） | 成熟；自研遍历易漏错误/深度/符号链接；不引入 jwalk/ignore | R1 |
| 执行器 fd 相对安全操作 | `REUSE_DEPENDENCY`（rustix） | `rustix = "1"` features fs（锁 1.1.6） | safe 封装且满足 `unsafe_code=forbid`；避免 libc unsafe | R1 |
| plist 解析 | `REUSE_DEPENDENCY`（plist） | `plist = "1"`（锁 1.10.5） | 纯 Rust XML/二进制 plist；替代解析 `plutil` 输出 | R2/R3 |
| 规则 TOML 解析 | `REUSE_DEPENDENCY`（toml） | `toml = "1"`（锁 1.1.2） | 只读内嵌规则；减少手写解析 | R1 |
| 文件哈希（重复文件） | `REUSE_DEPENDENCY`（R5 可选 blake3）或已有 sha2 | 锁 1.8.9 / 0.10.9 | 仅 R5；不早引入 | R5 |
| 系统清理规则引擎 | `IMPLEMENT_INDEPENDENTLY` | 自研 + 参考 Mole 保护/删除漏斗（GPL 不可复制） | 规则 schema/行为独立设计；不复制规则数据 | R1（最小）/R4 |
| 应用发现与身份 | `IMPLEMENT_INDEPENDENTLY` | 系统 API（Info.plist/codesign） | 不依赖 Spotlight/私有 LS；Pearcleaner 发现方式不够 | R2/R3 |
| 应用关联文件归属 | `IMPLEMENT_INDEPENDENTLY` | 自研证据模型（参考 Pearcleaner/Lemon 证据种类） | 只把精确证据当 L1；名称启发式仅展示 | R3 |
| 应用卸载执行/恢复 | `IMPLEMENT_INDEPENDENTLY` | 隔离区 + 官方卸载器引导 | 拒绝 root Helper/自动脚本（Pearcleaner/Lemon 教训） | R3 |
| 应用残留识别 | `IMPLEMENT_INDEPENDENTLY` | 精确 Bundle ID 无主 + 启发式标注 | 默认不选；防误删 | R4 |
| 开发项目发现与生态规则 | `IMPLEMENT_INDEPENDENTLY` | 数据驱动 TOML + manifest 上下文（参考 Kondo 生态表） | Kondo 目录名/枚举模型有误判与功能缺口 | R2 |
| Rust 构建产物清理 | `IMPLEMENT_INDEPENDENTLY` + `REFERENCE_ONLY`（cargo-sweep 指纹解析思路） | `cargo metadata` + 持锁协议 + 自研核心；MIT 思路借鉴 | cargo-sweep 无 lib/unmaintained/atime/无锁/失败仍计数；组合方案 6 | R1 仅增量清理（fingerprint/deps 等仅统计）/R2 精细 |
| Git Worktree 生命周期 | `IMPLEMENT_INDEPENDENTLY` | git 子进程 porcelain + R0.1 三级证据（祖先关系=明确已集成；内容等价=疑似仅人工审查）（Worktrunk 思路，MIT/Apache）；V1 实测补充 | Worktrunk hooks 自动执行/CLI 形态；不依赖其库/CLI | R1 只读+构建产物清理 / R2 移除 |
| Worktree 构建缓存复用（reflink） | `DEFER` | 仅研究（`research/worktrunk.md`） | 依赖创建 Worktree 的入口，本产品暂不创建；并发风险 | 未排期 |
| AI Agent 遗留 | `DEFER`（清理） / R2 只读提示为 `IMPLEMENT_INDEPENDENTLY` | `session_host` 只读 + 保护内置表 | 第一版永不清理会话；外部 Agent 未知 | R2 |
| 清理 MCP（只读） | `DEFER` | — | 需独立安全评审；不暴露 confirmToken/执行 | R2 后评估 |
| 磁盘空间分析 | `IMPLEMENT_INDEPENDENTLY`（R5；R1 预留聚合模型） | 自研 + 参考 Mole Go analyze 的 `getattrlistbulk`/clone-id 技术 | 适配统一扫描器/统计口径 | R5 |
| 大文件 | `IMPLEMENT_INDEPENDENTLY` | 统一扫描器 collector | 简单、默认不选 | R5 |
| 重复文件 | `IMPLEMENT_INDEPENDENTLY` | 自研分层（size→inode→首尾→hash→复核） | 无直接参考项目实现质量 | R5 |
| 相似图片 | `DEFER`（不排期） | — | 价值/风险比低 | — |
| 启动项管理 | `DEFER`（R6 只读评估） | 系统 API/系统设置引导 | 复杂度/风险高；无稳定统一启停 API | R6 |
| 隔离区/恢复/journal | `IMPLEMENT_INDEPENDENTLY` | 自研状态机 + SQLite journal（参考 Agentdisk containment 对抗思路） | Agentdisk restore 缺口/弱 recheck 不可照搬 | R1 |
| 规则远程更新/插件 | `REJECT` | — | 供应链/权限/复杂度 | — |
| 特权 Helper / root daemon | `REJECT` | — | 违反最小权限；不需 root 即可满足目标 | — |
| 全盘持久索引 / FSEvents 增量（R1–R2） | `REJECT`（当前阶段） / R5 再评估 | — | V5 显示按需扫描足够 | — |
| 清理产品自身（参考项目整仓） | `REJECT`（代码/资源/规则复制） | — | GPL/Commons Clause/工程缺陷 | — |
| Windows/Linux 实现 | `DEFER` | 仅 trait 边界 | 未验证不声称 | 后续 |

## 2. 共享与去重原则（避免多项目覆盖同一能力）

| 能力重叠 | 主方向选择 | 被放弃 | 理由 |
| --- | --- | --- | --- |
| 应用卸载 | 自研证据模型 + 系统 API + 隔离区 | Pearcleaner 私有框架/Helper/启发式；Lemon daemon/私有 LS | 安全边界与许可 |
| 垃圾规则 | 内嵌 TOML + 专用检测器 | Lemon XML 规则；Mole shell 函数 | 可测试/可审查/非 GPL |
| 开发清理 | Rust 检测器 + 生态 TOML | Kondo 枚举；Mole purge shell | 上下文正确性与跨平台 |
| Rust 清理 | cargo metadata + 自研 | cargo-sweep crate/CLI | 无 lib/无锁/atime |
| Worktree | git porcelain + 自研三级证据（R0.1：祖先=明确；内容=疑似仅人工） | Worktrunk CLI/lib；Agentdisk 自研部分 | hooks/弱 recheck/GUI 可控 |
| 磁盘分析 | walkdir/R5 getattrlistbulk + 自研聚合 | Mole Go analyze 代码 | GPL + 适配统一口径 |
| 隔离恢复 | 自研 + SQLite journal | Agentdisk quarantine 实现 | 修复其 recheck/restore 缺口 |

## 3. 允许的「合规借鉴」边界

- **可以借**：算法思想、行为规格、公开协议/命令行语义（git porcelain、cargo metadata、patch-id、merge-tree、getattrlist 常量）、界面信息架构概念（不抄文案/像素）。
- **不可以**：复制/翻译源码；复制规则文件/应用特例清单/文案/图标/截图；用改名/翻译规避许可。
- **如必须复制 MIT/Apache 片段**：在 `crates/muxlayer-cleanup/THIRD_PARTY_NOTICES.md` 登记（项目、commit、版权人、许可全文、文件/函数）；R0 未复制任何代码（仅 `research/` 文档中引用行号与短句）。

## 4. 对用户提问 B（MuxLayer 当前工程）的直接回答索引

1. 已具备基础能力 → `architecture/capability-reuse-matrix.md`（存储/事件/错误/fsutil/UI/i18n/session_host/process_detect 等）。
2. 可直接复用模块 → 同上 + 本文 §1 `REUSE_EXISTING_MUXLAYER` 行。
3. 缺少核心能力 → 扫描器、规则引擎、保护策略、计划/执行/复核、隔离区、fd 删除、目录选择、Checkbox/Table/Progress、进度/取消任务管理。
4. 新进程？→ 否。5. 新数据库？→ 否（复用 SQLite 新表）。6. 原生 Helper？→ 否。7. 管理员权限？→ 否。8. FDA？→ 不默认申请。9. 影响网络中心/Agent Gateway？→ 否（依赖隔离、只读复用 session_host 可选）。10. 接入方式 → 新 crate + src-tauri cleanup 模块 + 前端 cleanup 页 + 一行导航。

## R0.1 复用决策补充（权威）

- **D8**：`crates/muxlayer-cleanup` 私有授权（`publish = false`、`license = "UNLICENSED"`）；所有第三方思路仅参考/独立实现，不复制受限制代码/规则/文案/资源；不改根/MeshVia 许可。
- **D6**：Cleanup MCP 暂缓，R1 不建设；不提供任何模型直接执行清理的接口。
- **R1 依赖**：仅引入锁内 `walkdir 2`、`rustix 1 (fs)`（新 crate 直接依赖）；**R1 不引入** plist/toml/blake3/objc2 新 features/dialog 插件；依赖决策同上表，cargo deny/tree --locked 入 T2 门禁。
- **Worktree 判定**：仅参考 Worktrunk 思路并独立实现；不调用 `wt` CLI/库、不执行项目 hooks。
- **R0.1 原型**：纯 HTML/CSS/JS（浏览器运行），引入字体 Geist（SIL OFL 1.1，随原型 `fonts/LICENSE.txt` 分发，允许嵌入/打包）；不复制任何第三方项目资源/图标/文案；无第三方 JS 库。
