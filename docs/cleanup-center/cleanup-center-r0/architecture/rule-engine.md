# 清理规则引擎（Rule Engine）

> 依据：`research/kondo.md`（硬编码枚举规则表的局限）、`research/cargo-sweep.md`（Cargo 专用逻辑不能用通用规则表达）、`research/mole.md`、`research/pearcleaner.md`（名称启发式的误判教训）、`security/protection-policy.md`。

## 1. 结论：内置规则数据 + 专用检测器，不做通用脚本引擎

- **纯路径规则**（缓存目录、日志、旧安装包、系统临时文件等）→ 用**编译期内嵌的声明式规则表**（TOML，`include_str!` 进二进制）描述，规则可读、可审、可单条回归测试。
- **需要项目/系统语义的能力**（Rust 构建产物、Git Worktree、应用关联文件、重复文件）→ **Rust 专用检测器**，因为需要调用 `cargo metadata`、`git`、`plist`/`codesign`、文件身份与内容哈希，不能用路径模式表达。
- **不做**：远程规则下载、用户可执行脚本、任意正则/表达式语言、第三方清理插件、运行时解释器。规则引擎不是脚本运行环境。
- 用户唯一可写的规则是**保护/排除项**（`ProtectionRule`），只能增加保护，不能增加清理范围。

## 2. 规则数据模型（`CleanupRule`）

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `id` | string（如 `macos.app_cache.v1`） | 稳定唯一 ID；变更语义必须换版本号或新 ID |
| `name_key` | i18n key | UI 名称（中英） |
| `version` | u32 | 规则语义版本 |
| `source` | `BuiltIn` / `Detector` | 内嵌规则表 or 专用检测器 |
| `platforms` | `["macos"]` 等 | 适用平台 |
| `min_os_version` / `max_os_version`（可选） | string | 适用系统版本；不满足则不启用 |
| `app_identity` | 可选 `{bundle_id, team_id?}` | 应用专项规则（可选） |
| `project_type` | 可选 `rust`/`node`/`go`/... | 开发规则 |
| `match` | `MatchExpr`（受限） | 见 §3 |
| `exclude` | `Vec<MatchExpr>` | 规则级排除 |
| `conditions` | `Vec<Condition>` | 见 §3 |
| `evidence` | enum | 归属证据等级（`ExactBundleId`/`ContainerMetadata`/`Entitlement`/`LaunchAgentLabel`/`PathConvention`/`NameHeuristic`/`ProjectContext`/`CargoMetadata`/`GitPorcelain`…） |
| `regenerable` | enum | `Regenerable`（可重建）/ `Downloadable`（可重新下载）/ `Restorable`（可从隔离恢复）/ `UserData` / `Unknown` |
| `risk_tier` | `A`–`F`（见 §5） | 风险分类（决定默认行为/文案） |
| `impact_key` | i18n key | 清理影响说明（重建成本/是否需要网络） |
| `recommend` | enum | `Recommended` / `Review` / `NeverAuto` |
| `default_selected` | bool | 是否默认勾选（仅对 A 类允许 true） |
| `batch_allowed` | bool | 是否允许批量勾选/一键 |
| `action` | enum | `DirectDelete`（A 类可再生）/ `Quarantine`（默认恢复）/ `Trash` / `NativeCommand{kind}`（`git worktree remove`、官方卸载器引导） |
| `requires_confirm` | enum | `None` / `PlanConfirm`（汇总确认）/ `ItemConfirm`（逐项/单独确认） |
| `permission` | enum | `User` / `AdminRequired`（仅展示，不自动提权）/ `FullDiskAccessHelp`（只引导） |
| `verify` | enum | 执行后验证方式：`RevalidateMeta` / `RebuildableCheck` / `None` |
| `min_age_days` / `max_age_days` | 可选 | 基于 mtime 的时间条件（不是 atime） |

- 规则判定输出 **`CleanupItem`**：`{ path(s), rule_id, tier, evidence_level, logical/alloc bytes, default_selected, reason, action, recoverable, confidence }`。
- **归属唯一化**：对每个路径按优先级 `保护 → 用户排除 → 专用检测器 → 内置规则（按 id 排序）` 取**第一个**命中，同一路径只归一个 rule，避免多规则重复统计（`disk-accounting.md` §3）。

## 3. 受限匹配表达式与条件（防误伤）

`MatchExpr`（只允许以下组合，不支持正则回溯/任意脚本）：

| 形式 | 语义 | 示例 |
| --- | --- | --- |
| `ExactDir { root: Home\|Root, rel: "Library/Caches" }` | 精确目录（逐段规范化比较） | `~/Library/Caches` |
| `ExactChildOfDir { root, rel_dir, child: "bundle_id" }` | 某目录下名为 `<bundle_id>` 的子项 | `~/Library/Caches/<bundle_id>` |
| `SuffixInDir { root, rel_dir, suffix: ".savedState" }` | 目录下带后缀项且前缀为应用 Bundle ID | Saved Application State |
| `WithinProject { marker: "Cargo.toml", artifact_rel: "target", context: "cargo_metadata" }` | 必须项目上下文 + 专用检测器确认 | Rust target |
| `Detector` | 完全交给专用检测器 | Worktree / App ownership |
| `PresetExpansion` | 仅内置展开常量（如浏览器缓存路径表） | 浏览器缓存 |

`Condition`（全部满足才命中）：
- `IsDir` / `IsFile` / `IsSymlink`（symlink 永不作为可清理目标）
- `ModifiedBefore(days)` / `ModifiedAfter(days)`（mtime；**不使用 atime**，对比 cargo-sweep 用 atime 在 noatime 下不可靠的教训）
- `OwnerBundleIdEquals(evidence)`（应用规则）
- `AppNotRunning(bundle_id)`（应用缓存/偏好：应用运行中则只展示不建议）
- `NotInProtectedPath`
- `NoBuildLock`（构建目录检查）
- `UserConfirmed(true)`（默认不选，需逐项确认）

**硬禁止**：任何规则不得命中这些根（保护策略优先，见 `security/protection-policy.md`）：`/System`、`/bin`、`/sbin`、`/usr`（除 `/usr/local` 用户区需明确规则）、`/private/etc`、`/Library/Apple`、MuxLayer 自身安装目录与数据目录、`~/.ssh`、`~/.gnupg`、Keychain、iCloud Drive 目录、照片库、`~/Documents`/`~/Desktop`/`~/Downloads`（大文件功能只读展示，不在智能清理范围）、Git 主工作树、当前未提交修改。

- 匹配路径必须先规范化并验证「仍在规则允许根之下」（拒绝 `..`、拒绝 symlink 目标改写、拒绝挂载点以上逃逸）；路径比较按组件（`Path::starts_with`）而不是字符串 `contains`——Pearcleaner 大量使用 `contains` 正是误判来源。

## 4. 规则来源与升级

| 来源 | 机制 |
| --- | --- |
| 内置规则表 | `crates/muxlayer-cleanup/rules/*.toml`，`include_str!` 编译进二进制；启动/测试时解析并校验 schema；`RULE_SET_VERSION` 常量写进扫描结果与历史记录（可追溯当时用的规则版本） |
| 专用检测器 | Rust 模块：`detectors/{cargo,worktree,app,leftover,ecosystem,...}`，每个返回 `CleanupItem` 或 `ReviewFinding` |
| 用户保护 | 存储于 SQLite（`cleanup_protections`），优先级最高，只能扩大保护（路径/项目/应用/文件类型/模式） |
| 远程规则 | **不引入**。如未来需要，必须独立论证签名校验、回滚、最小权限与逃逸测试；R1–R6 不做 |

- 规则升级 = 发版；历史记录保存 `rule_set_version` + `rule_id` + `rule_version`，保证旧清理记录可解释。
- 每条规则的回归测试：`rules/tests/<rule_id>.rs` 或表驱动 fixture（临时目录构造路径/时间/上下文，断言命中/不命中/默认勾选/风险等级）。运行时不做动态加载。

## 5. 风险分级与默认行为（与 `security/cleanup-risk-matrix.md` 对齐）

| Tier | 含义 | 示例 | 可展示 | 推荐 | 默认勾选 | 批量 | 确认 | 执行方式 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A 可再生缓存 | 删除后自动重建/重新生成，成本低 | 应用缓存（未运行应用）、开发增量缓存（旧且未构建中）、日志（按规则）、系统临时文件（过期） | ✓ | ✓ | ✓（仅 A） | ✓ | 计划确认 | 直接删除 |
| B 高重建成本产物 | 可重建但耗时/耗网络 | Rust `target/debug/deps`、`node_modules`、Go build cache、Xcode DerivedData、整个 profile | ✓ | 视情况（Review） | ✗ | ✓（需选中） | 计划确认 | 直接删除（需构建锁/活跃检查） |
| C 可重新获取 | 旧安装包、下载缓存、可再下载模型 | 旧 `.dmg/.pkg`、`~/.cargo/registry/cache` | ✓ | ✗ | ✗ | ✗ | 计划确认 | 隔离/废纸篓 |
| D 应用配置与运行数据 | 偏好设置、Application Support、浏览器用户资料 | `~/Library/Preferences/<id>.plist`、应用 Support | ✓（仅卸载详情） | ✗ | ✗ | ✗ | 逐项确认 | 隔离 |
| E 用户数据/未提交成果 | 文档、照片、未提交修改、未跟踪/ignored 文件、AI 对话 | Worktree 未提交文件、Session、`.env` | 仅专项视图（如 Worktree 只读状态/大文件） | ✗ | ✗ | ✗ | 单独确认 + 默认保留 | 隔离（Worktree 走 git 语义） |
| F 系统关键/无法确认 | `/System`、密钥、共享数据、未知归属 | — | 只读或隐藏 | ✗ | ✗ | ✗ | **禁止删除** | 禁止 |

- 「默认勾选」只对 A 类且 `batch_allowed && conditions 全部满足` 的条目生效。
- 启发式名称匹配（如应用关联文件中「名字相似」）一律 **C/D 级以下，`default_selected=false`，`ItemConfirm`，不进智能清理**。

## 6. 专用检测器职责边界

| 检测器 | 输入证据 | 输出 | 依据 |
| --- | --- | --- | --- |
| `CargoTargetDetector` | `cargo metadata --no-deps`（`target_directory`、`build_directory`、targets、profiles）+ `.cargo-lock` flock + fingerprint JSON | profile/目录级清理候选项、构建中状态、工具链信息 | `research/cargo-sweep.md`、V2 |
| `WorktreeDetector` | `git worktree list --porcelain`、`git status --porcelain=v2 --ignored=matching`（`GIT_OPTIONAL_LOCKS=0`）、`git branch --merged`/`rev-list`/`cherry`/patch-id | Worktree 状态与风险、可移除建议（从不自动移除） | `research/worktrunk.md`、V1 |
| `ApplicationDetector` | Info.plist（`plist` crate）、`codesign`（可选）、`lsappinfo`/`NSRunningApplication`、容器 metadata、LaunchAgent plist、pkgutil/brew 记录、mdls | 应用列表、关联文件及证据等级 | `research/pearcleaner.md`、V4 |
| `EcosystemDetector` | 项目标记文件 + 产物目录白名单（Node/Go/Python/Swift/Xcode/Android/Docker 等） | 项目级产物候选项 | `research/kondo.md` |
| `AgentArtifactDetector` | Agent 数据目录 + MuxLayer 自有 Agent Session 状态（复用 `session_host`），仅只读标注，v1 不清理会话数据 | 提示项（Review） | `product/agent-artifacts.md` |

每个检测器都必须输出 `evidence` 与 `confidence`（`Certain`/`Likely`/`Heuristic`/`Unknown`），再映射到 Tier；**`Unknown` 永远不进入默认可清理集**。

## R0.1 规则引擎修订（权威）

- **R1 规则范围**：仅 Rust incremental 清理候选（结构校验 + 锁协议 + 保护 + 共享/未知/候选二进制排除）；`.fingerprint`/`deps`/`build`/`doc` 仅统计、不是规则可清项；R1 无临时文件/日志/系统清理/应用规则。规则表（TOML 内嵌）机制保留给 R4，但 R1 不引入 `toml` 依赖，除非 R1 确有规则需求（R1 规则逻辑由 Rust 专用检测器实现）。
- **未来纯路径规则（R4）**：日志/临时文件必须带「归属证据 + 内容类型/可再生性 + 专用规则 + 应用运行状态 + 保护/引用/验收/用户自定义检查」，不得仅按时间/路径/文件名判安全；未确认归属默认不选/不递归整目录；不把整个 `~/Library/Logs` 或 `$TMPDIR` 视为可清理区域。
- **规则模型字段**：Rule ID/名称/版本/来源/平台/适用系统版本/应用身份/项目类型/匹配路径/匹配条件/排除条件/文件时间/归属证据/可再生性/风险等级/清理影响/推荐状态/默认选中/保护策略/执行动作（A 类确认后可直接删除；需恢复能力走隔离）/恢复方式/权限要求/验证方式。
- **约束**：声明式规则不能突破允许路径范围（根白名单/保护列表由代码强制，规则只能缩小不能扩大）；不得演变为通用脚本运行环境；禁止远程规则下载/脚本执行/第三方任意清理插件；规则不得绕过保护（`.env`/密钥/系统/Agent/共享等）；单条规则必须有正/负样本回归测试。
- **保护优先级**：永久保护 > 清理规则 > 批量选择/用户勾选；未知/无法确认默认不是可清理。
