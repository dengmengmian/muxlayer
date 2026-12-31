# 02 现有能力清单

状态口径：**已实现** = 源码可找到完整扫描/计划/执行/恢复链路；**部分** = 仅发现或只读、或大量前置条件；**未实现** = 无源码路径；**Windows** 一列只看 `crates/muxlayer-cleanup` 与 Tauri 适配层实际代码。

| 模块 | macOS | Windows | 关键源码 | 实际能力与边界 |
|---|---|---|---|---|
| 智能清理 | 已实现（范围窄） | 未实现 | `rules.rs:50-235,572-1210` | 13 条规则（1.13 版本表）：应用缓存、Homebrew 缓存、应用日志、崩溃报告、用户临时文件/目录、5 个浏览器缓存、安装包、应用残留。仅按 `~/Library/Caches` 下 reverse-DNS 目录名 + 已安装应用 bundle id 匹配；临时目录仅扫 `TMPDIR`，跳过 `/tmp`、`/var/tmp` 等共享目录。 |
| 开发项目扫描 | 已实现 | 不可编译 | `scan.rs`、`rustmod.rs`、`ecosystem.rs` | 发现 Rust/Node/Go/Python/Swift/Git 项目；仅 Rust/Node/Python/Swift 有资产规则；`go.mod` 只识别项目，不产出项目级清理候选；`.git` 作为项目标记。全盘/Home 模式下噪声剪枝 `HOME_NOISE_DIRS` 排除 `.cache .npm .pnpm-store .yarn .rustup .cargo .gradle .m2 .nvm .pyenv .rbenv .local .Trash Applications Music Movies Pictures Public`。 |
| Rust 构建产物 | 已实现（证据最严格） | 不可编译 | `rustmod.rs:1220-2600`、`rustunits.rs` | 仅验证过的 Cargo 版本（1.90/1.94/1.95/1.98 能力表）且非共享 target；incremental 按 session unit 快照，profile bundle 需指纹哈希/硬链接/对象头证据；`deps/.fingerprint/build` 多数仅统计（`RowStatus::Stat`）；根二进制/`.d` 输出受保护。 |
| Node.js | 部分 | 不可编译 | `ecosystem.rs:855-980` | `node_modules`（非默认选中、需重装/联网）、`.next/cache`、`.nuxt/cache`、`.turbo`、`.vite`、`.parcel-cache`。不识别 pnpm workspace 根/store 链接语义（仅标记存在 `.modules.yaml`）；不检查是否被 Git 跟踪；无全局 npm cache 清理（只读统计）。 |
| Python | 部分 | 不可编译 | `ecosystem.rs:981-1201` | `.venv/venv`（需 `pyvenv.cfg`，非默认）、`__pycache__`、`.pytest_cache`、`.mypy_cache`、`.ruff_cache`；项目内用 `WalkDir` 深度 8 找缓存；conda 不清理。 |
| Swift / Xcode | 只读/阻断 | 不可编译 | `ecosystem.rs:1202-1245,1935-1975` | 项目 `.build` 生成 high risk 资产，但 `requires_network=true`；含 `checkouts`/`repositories` 追加阻塞条件；Xcode DerivedData 仅全局只读逐项目统计，不可清理；Archives/Simulators/DeviceSupport 无规则。 |
| Go | 仅全局缓存 | 不可编译 | `ecosystem.rs:1645-1755` | 官方 `go clean -cache`（GOCACHE）可清理；GOMODCACHE/GOPATH 只读；无项目级 Go 产物（vendor/bin）规则。 |
| Java/Kotlin/Maven/Gradle/Android | 未实现 | 未实现 | — | 无扫描器、无规则；`.gradle` 仅在若干剪枝列表中。 |
| Git / Worktree | 已实现（只读分析 + 受控移除） | 不可运行 | `worktree.rs`、`worktree_remove.rs` | 解析 `git worktree list --porcelain -z`、`git status --ignored -z`、`merge-base`/`cherry`；主树/锁定/detached/submodule/脏/未跟踪/未知 ignored 均阻断；移除走 `git worktree remove` 仅在全部验证通过时。无 Git LFS/共享对象清理。 |
| 全局缓存 | 部分 | 不可编译 | `ecosystem.rs:1390-2010` | Cargo registry/git、npm `_cacache`、Yarn、Go mod、pnpm sibling 只读；pnpm store prune、go clean -cache、pip cache purge 三个官方命令可执行（路径白名单 + 工具版本校验 + 执行前复核）；Electron 下载缓存树快照；Xcode DerivedData 只读。 |
| 软件卸载 | 部分（仅应用+关联文件，隔离/删除） | 未实现 | `app.rs`、`apps_api.rs` | 发现 `~/Applications`、`/Applications`（可配置额外目录）；读取 Info.plist、codesign、MAS receipt、Homebrew Caskroom、pkgutil receipt；关联目录证据 L1/L2/L3；`official_uninstall` 仅作为提示/状态，**不调用官方卸载器**；无系统扩展/PrivilegedHelperTools/登录项归属；Windows 无任何应用发现/注册表/MSI/MSIX。 |
| 应用残留 | 部分 | 未实现 | `app.rs:1987-2180`、`rules.rs:1145` | 按 bundle id 精确命名的 `~/Library/{Caches,Logs,HTTPStorages,WebKit,Application Support,Application Scripts,Containers,Saved Application State,Preferences}`、LaunchAgents（用户级可选，`/Library` 标记 system_level 只读）、LaunchDaemons 只读；仅对“未安装”bundle id 生成残留项，用户数据与共享厂商目录不做语义区分。 |
| 启动项管理 | 部分（只读） | 未实现 | `startup.rs` | 只读发现 LaunchAgents/LaunchDaemons/app 内 helper；`launchctl list/print` 仅报告状态；不修改、不启用/禁用、不调用 `sfltool`/BTM；Windows 服务/计划任务/启动项无实现。 |
| 磁盘空间分析 | 已实现（单线程） | 不可编译 | `disk.rs`、`snapshot.rs` | 12 个扩展名/路径上下文类目；不跟 symlink、同挂载/设备边界、package 作为叶子；`blocks*512` 分配空间，硬链接全局去重；不识别 APFS clone、稀疏/压缩拆分，`clone_uncertain=true`；导航树 100 万节点上限；快照仅记 ≥256 KiB 文件。 |
| 大文件 | 已实现（快照派生） | 不可编译 | `large.rs` | 默认阈值 100 MiB（`manager.rs` 设置默认）；只读元数据；跳过 build/package/内部目录，云占位符标记不可选，数据库/VM/应用数据 warning；最多 50k 候选 / 查询分页；不读内容。 |
| 重复文件 | 已实现（有缺陷边界） | 不可编译 | `dupes.rs` | 大小分组 → 头/中/尾采样指纹 → 全文件 SHA-256 → 字节级流式确认；硬链接单列不成组；最少保留 1 份由前端/计划约束；默认最小 4 MiB；无哈希缓存、无 clone 检测、单线程哈希循环。 |
| 隔离区 / 恢复 | 已实现（macOS/Unix） | 未实现（stub 返回 unsupported） | `fileops/`、`execute.rs`、`store.rs` | 同卷 `renameat2(NOREPLACE)`、搬后身份复检、失败回滚；恢复不覆盖已有文件、可重建父目录需在允许 root 内；永久清除前校验 dev/ino/kind；跨卷拒绝。 |
| 清理历史 | 已实现 | 未实现 | `store.rs:414-880` | SQLite 记录计划项、结果、freed/quarantined/shared 字节、重启中断恢复为 `recovery_required`。 |
| 全盘扫描协调 | 部分（串行 + 各自为政） | 未实现 | `src/store/cleanupScan.ts` | 顺序 disk→large→dupes→dev→smart；每阶段 300ms 轮询；无共享开发/磁盘清单；阶段之间无缓存中间结果传递。 |
| 增量刷新 | 部分（仅内存快照） | 未实现 | `snapshot.rs:1102-1565`、`scope_api.rs:406-563` | 只对磁盘共享快照做计划-提交两阶段刷新：目录 mtime 变化才重枚举，未变目录对所有**已记录文件（≥256 KiB）** 逐个 lstat；基线总量不更新（`totals_basis=baseline_after_incremental_refresh`）；无 FSEvents/USN，重启快照丢失。 |
| 保护规则 | 已实现（Unix 语义为主） | 部分（路径规则可编译但系统保护按 Unix 前缀） | `protection.rs:154-250,385-470` | 内置保护系统路径（`/System /Library /usr /bin /sbin /dev /Applications` 等）、`.git/.ssh/.gnupg/.claude/.codex/.cursor/.muxlayer/MindSpace`、`.env*/密钥/证书`、`CLAUDE.md/AGENTS.md`；用户规则 path/pattern/exclude/app 只增不减；Windows 下没有 `%ProgramFiles%`、`%SystemRoot%`、注册表、回收站等保护语义。 |
| Windows 支持 | — | 未实现 | `platform.rs:19-76`、`tree.rs`、`fileops.rs`、`fs_safety.rs`、`disk.rs`、`rustunits.rs` | `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc` 失败 15 个错误；即使修复编译，`meta_dev/ino=0`、`nlink=1`、`blocks=len/512`，`tree/fileops/fs_safety` 均为返回 `unsupported_platform` 的 stub。Tauri 平台层 `running_apps`、`pick_folder`、`reveal_in_finder`、`mdls` 等非 macOS 分支均为未实现错误或空结果。 |

## 结论

- 产品能力集中在“macOS 开发构建产物 + 有限智能清理 + 隔离功能”，不是完整的跨平台磁盘智能/清理引擎。
- 大量需求列表中的类别（Java/Gradle/Android、Docker/容器、AI 模型与工具缓存、国内常用软件、Xcode 多项、系统更新残留、Windows 全部）没有规则实现；这些不是“未测试”，是“无代码路径”。
