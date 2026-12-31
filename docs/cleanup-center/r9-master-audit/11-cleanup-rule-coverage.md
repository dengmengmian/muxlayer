# 11 清理规则覆盖矩阵

状态定义：**实现**=有扫描/候选/安全约束；**部分**=只读统计/仅部分子类型/强前置条件；**无**=无代码路径。默认选择策略以 `rules.rs` / `ecosystem.rs` 当前代码为准；“可清理”不等于“默认选中”。

| 类别 | macOS | Windows | 发现与依据 | 清理/默认/风险 | 保护与恢复 | 现有测试 | 缺口与建议 |
|---|---|---|---|---|---|---|---|
| 通用：用户缓存 | 部分 | 无 | 仅 `~/Library/Caches/<reverse-DNS>` 且 bundle id 匹配已安装应用、非浏览器；`com.apple.*` 排除 | 隔离区；tier A；运行中阻断、无法确认运行状态不默认勾选 | 受保护应用/自身/敏感应用阻断；可恢复 | `r4_smart_rules_test` | 不覆盖 `Library/Application Support` 缓存、无 bundle id 的目录、非安装应用缓存（残留规则覆盖一部分）；Windows `%LocalAppData%`/`%ProgramData%` 无规则 |
| 通用：临时/日志/崩溃 | 部分 | 无 | 临时仅 `TMPDIR` 下 7 天/30 天项（跳过 `/tmp`、`/var/tmp`）；应用日志按 bundle id + 7 天 + 最多 800 文件；崩溃报告仅 `DiagnosticReports` 顶层扩展名 | 全部手动、逐项确认、隔离区 | 运行中阻断；共享临时目录跳过 | `r4_smart_rules_test`、`r6_startup_test` | `/tmp`、`/var/tmp` 永久不做是保守设计，但“系统临时目录清理”需求未满足；无缓存文件大小上限；无 Windows 事件日志/临时目录 |
| 通用：下载/安装包/废纸篓 | 部分 | 无 | `~/Downloads` 仅 dmg/pkg/mpkg 手动；垃圾篓仅统计 + 显式 `purge_trash` | 安装包从不默认；废纸篓**永久清除**（不可恢复） | 保护规则；符号链接跳过；无回收站恢复 | `r4_smart_rules_test` | zip 等归档不识别；无“下载残留/更新残留”语义；Windows 回收站无实现 |
| 浏览器缓存 | 部分 | 无 | Chrome/Chromium/Edge/Brave 的 `Cache/Code Cache/GPUCache/ShaderCache/...` 与 Firefox `cache2/startupCache`；按 profile 目录 | 隔离区；当前仅运行状态已知且非运行才默认选中（本轮 harness `running_known=false` → 全部不默认） | 运行中阻断；只碰缓存目录不动 profile/Cookie/密码 | 前端/i18n + 静态 | Safari/Arc/Opera/Vivaldi/Brave?（Brave 有；Arc/Opera/Vivaldi 仅前缀表无 VENDORS 规则）无规则；不支持独立 profile 路径/多用户；无 Windows 浏览器目录（`%LocalAppData%`/`%AppData%`） |
| Rust | 部分（严格） | 无 | `cargo metadata --offline --no-deps` + `.cargo-lock` 锁探测 + incremental session 快照 + profile bundle 快照/指纹/硬链接/对象头证据；仅 1.90/1.94/1.95/1.98 白名单 | incremental 候选直删类（`Candidate`）按 `keep_days` 默认选中；profile bundle 资产默认需 stale；不清理根二进制与 `.d/rlib/rmeta` 根输出 | 共享 target/build 保护、构建锁阻断、路径授权、保护规则、目录快照执行前复核 | `r21_rust_test`、`r22_*`、`rust_profile_test`、`cargo_lock_test` | **Cargo 1.98 拆分 build-dir 发现 bug**（`.cargo-build-lock` 未识别，见 25/R9-005）；无 Cargo registry 缓存清理（只读）；无 sccache 清理；1.94/1.95 未装本机无法复验；Windows target 编译失败 |
| Node.js | 部分 | 无 | `package.json` 存在即识别；`node_modules`、`.next/cache`、`.nuxt/cache`、`.turbo`、`.vite`、`.parcel-cache` 树快照 | `node_modules` 不默认（需重装+网络）；工具缓存可默认（stale）；隔离区 | 树内 `.env`/密钥/`.git` 等使整个资产不可清理；符号链接不跟随 | `ecosystem_test`（node_modules 保护/外部符号链接） | **不检查 Git 跟踪状态**（夹具确认 Git 跟踪的 node_modules 仍可清理，虽为手动+可恢复）；pnpm 硬链接/Store 跨项目空间未精确；无 Yarn PnP/Bun/Electron 精确规则；无 Windows |
| Python | 部分 | 无 | `pyproject.toml/requirements.txt/setup.py`；`.venv/venv` 需 `pyvenv.cfg`；`__pycache__` 校验；`.pytest_cache/.mypy_cache/.ruff_cache`；每项目额外 WalkDir 深度 8 | venv 不默认（高风险、需重装）；缓存可默认；隔离区 | 树内密钥/`.env` 阻断；editable 标记；Conda 不清理 | `ecosystem_test` | 不对 `~/.cache/pip` 做清理（仅只读/官方 pip cache purge 全局）；无 uv cache 清理（只读）；Python walk 性能差；无 Windows |
| Go | 部分（仅全局） | 无 | 项目仅识别 `go.mod`，无项目级候选；全局 `GOCACHE` 官方 `go clean -cache` | 官方命令；需工具版本与路径校验；不删 GOMODCACHE/GOPATH | 执行前路径复核 | `ecosystem_test`（go build cache 隔离重建） | 项目 `bin/`、测试缓存语义不覆盖；无 Windows |
| Java/Kotlin/Maven/Gradle/Android | 无 | 无 | 无 | — | — | — | 需求列表整类缺失：`.m2`、`.gradle`、`build/`、Gradle/Kotlin/Android SDK/模拟器/NDK；仅 discovery 剪枝 `.gradle` 不统计 |
| Apple 开发（Xcode/Swift/Homebrew） | 部分 | 无 | Swift `.build`（高风险+需网络，含 checkouts 阻塞；实测 770 MB 资产 `cleanable=0`）；Xcode DerivedData 只读；Homebrew 缓存手动（generic cache） | Swift 构建目录当前不可清理；DerivedData 仅展示 | 保护规则/树快照；无检查设备/模拟器占用 | `ecosystem_test`（部分） | Simulators、DeviceSupport、Archives、CocoaPods、Instruments 临时数据、Homebrew 下载缓存无清理；Swift `cleanable=0` 需定位原因（`requires_network`/保护条目） |
| Windows 开发（VS/MSBuild/NuGet/.NET/CMake/MSVC/SDK/Chocolatey/Scoop/winget/WSL） | — | 无 | 无任何规则或路径识别 | — | — | — | 整类缺失；不得按 `bin/obj/build` 名字直接删，需要项目文件/解决方案/包管理证据 |
| Git / Worktree | 实现 | 无 | 只读 git 命令；worktree 分类（主/链接、merged/未合并/不可确认、脏/未跟踪/ignored protected/regen/unknown、active task、submodule、locked、detached） | 受控移除/剪枝；主树与未知一律阻断；ignored 需全部可再生或有候选 | 执行前重新验证分支/HEAD/状态/锁；不自动 prune | `worktree_test`、`r22_worktree_test`、`worktree_remove_test` | 无 Git LFS/对象清理；Windows 无；聚合 git 子进程次数需优化 |
| Docker / 容器（Docker Desktop/Engine/BuildKit/Podman/OrbStack/Colima/WSL VHDX） | 无 | 无 | 无 | — | — | — | 整类缺失；VM/磁盘镜像在 dupes/large 中被标为受保护；需区分可回收内部空间与宿主实际释放 |
| AI 模型与工具（HF/Ollama/LM Studio/ModelScope/PyTorch/CUDA/Claude Code/Codex/VS Code/Cursor/Zed/JetBrains 等） | 几乎无 | 无 | 仅保护 `.claude/.codex/.cursor/.claude.md/.muxlayer` 等不被删；无任何模型/工具缓存发现 | — | 保护会话/配置/记忆 | 保护测试 | 模型下载/版本/临时文件、VS Code 缓存、JetBrains 缓存等无规则；需求要求“用户会话/记忆/凭证/配置默认保护”已部分满足但无分类计量 |
| 国内常用软件（微信/企业微信/QQ/腾讯会议/飞书/钉钉/UU/网盘/WPS/剪映） | 无专门规则 | 无 | 仅可能作为通用 `app_cache`（若 bundle id 在 Caches 下）；无聊天记录/文档分类 | — | 不会删 Application Support 主数据（无规则） | — | 整类缺失；需按厂商/共享目录模型保护用户数据，不能仅靠名称 |
| 系统更新/系统残留/启动项 | 部分（启动项只读） | 无 | startup 只读发现 LaunchAgents/Daemons/app helper/登录项（不调用 sfltool）；无系统更新缓存 | 只读，不修改；能力矩阵显示需 System Settings | 不提升权限 | `r6_startup_test` | Windows 服务/计划任务/启动项/更新清理缺失；macOS 更新残留/日志清理缺失 |

## 结论

- 13 条智能清理规则 + Rust/Node/Python/Swift 资产规则 + 3 个官方缓存命令，覆盖范围远小于需求清单。
- 有规则的类别里也普遍是“保守只读/手动/强前置”，这是安全优点，但必须在产品中显著区分“发现/只读”“可清理（需确认）”“推荐默认”，不能用“已覆盖”掩盖未实现类别。
- 优先级建议：P0 修复 Rust 1.98 split build-dir 不可见 + 建立跨平台枚举/计量基础；P1 补 Node/Python/Go/Java/Apple/容器/AI/国内软件的高价值规则与共享保护；P2 再扩展 Windows 全生态。
