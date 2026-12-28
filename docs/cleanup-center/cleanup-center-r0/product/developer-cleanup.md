# 开发清理（Developer Cleanup）

> 依据：`research/kondo.md`、`research/mole.md`（purge 内容证据/活跃度）、`research/agentdisk.md`（项目规则/硬链接）、`validation/feasibility-results.md` V2。核心差异化：项目发现必须是 **项目上下文 + 构建产物目录语义**，不是「目录名就叫 target 就删」。

> **R0.1 状态**：阶段前移并扩展 —— **R1** 交付多开发根/多项目发现与列表/搜索/排序/筛选/多选批量/占用分析、Rust 增量缓存安全清理、Worktree 只读发现与构建产物清理（见 `roadmap/r1-implementation-tasks.md`）。R1 非 Rust 生态仅识别与展示占用（不可清理）；其他生态清理 R2+。

## 1. 项目发现模型

| 维度 | 设计 |
| --- | --- |
| 扫描根目录 | **必须由用户显式配置**（设置 › 扫描范围：`dev_roots: Vec<PathBuf>`）；默认空，不默认递归 `$HOME`；支持多个根；根内可加排除路径（目录/前缀）；项目可单独「永久保护」 |
| 自动发现 | 遍历配置根：只查顶层标记文件（`Cargo.toml`、`package.json`、`go.mod`、`pyproject.toml`/`requirements.txt`/`setup.py`、`Package.swift`、`*.xcodeproj`/`*.xcworkspace`、`build.gradle*`/`settings.gradle*`、`pubspec.yaml`、`CMakeLists.txt`、`*.csproj`/`*.sln`、`Gemfile`、`Dockerfile`/`docker-compose.yml`、`electron-builder.yml` 等），以及嵌套 Git 仓库（含 `.git`） |
| Monorepo / Workspace | 顶层命中后**继续向下**检查子目录项目标记（与 Kondo 先命中即 `skip_current_dir()` 不同）；对 Cargo 使用 `cargo metadata --no-deps` 得到 workspace members 与唯一 target 目录；Node workspace（pnpm-workspace.yaml/workspaces）识别成员但产物统一按目录聚合；嵌套独立项目（非成员）各自成项 |
| 嵌套项目 | 允许；父子项目都记录（父为 monorepo 容器，子为成员），清理时路径归属唯一化、父子重叠压缩（`disk-accounting.md`） |
| Git Worktree | 通过 `git worktree list --porcelain -z` 列出 linked worktree 作为独立「工作区实例」挂在所属仓库下；每个 Worktree 的项目上下文及产物分别统计（不合并）；主工作树 + linked 同名项目的构建目录独立 |
| 单项目手动添加 | 用户可以「添加项目路径」绕过根目录配置（记录为 custom root） |
| 排除 | 用户排除路径/模式；默认排除 `.git`、`node_modules/.cache`? 不排除产物本身；保护路径（`**/.env`、密钥类、`.ssh` 等）永不命中 |
| 隐藏目录 | 扫描包含隐藏目录（`target`、`.build`、`.venv` 常见）；项目发现不因隐藏跳过（与 Kondo 的 `is_hidden` 跳过不同），但 `~/.Trash`/系统目录排除 |
| 不执行外部代码 | 不读取/执行项目 hooks、不运行 `build.rs`、不运行 npm scripts；Cargo 只运行 `cargo metadata --no-deps`（不触发构建；V2 实测）；Git 只运行只读查询；不调用 `cargo clean` |
| 取消与并发 | 与统一扫描器一致：多根并发 ≤ 2（默认）；可取消；权限错误不吞 |
| 符号链接 | 不跟随；项目根若本身是 symlink → 解析为真实路径后去重（记录） |

## 2. 项目概览维度与详情

- 列表列：项目 | 类型（Rust/Node/Go/Python/Swift/Xcode/...） | 可清理（估算，硬链接/克隆口径标注） | 主要产物 | 最近活动（mtime，仅展示） | 状态（未在构建/空闲 N 天/长期未动/活动中） | Worktree 数（R2）。
- 概览卡片：发现项目数、可重建产物总量（上限估算）、Worktree 占用、正在构建/活动数。
- 筛选/排序：按生态、按大小、按最近活动、搜索（名称/路径）。
- **项目详情 Inspector**（原型 `11b-dev-project-inspector.png`）回答：
  - 哪个项目占最多？→ 总占用 + 分项（各产物目录）。
  - 多少是源代码？→ 源代码大小仅统计展示、标注「永不清理」；依赖/构建产物/可重建分开。
  - 哪些目录仍在使用？→ 最近活动（mtime）、是否正在构建（构建锁）、最近 Cargo metadata/flock 状态、Worktree 活动（MuxLayer 会话已知/外部未知）。
  - 清理后影响？→ 重建成本文案（需重新编译/重新下载；离线不可用；pnpm store 仍在引用时释放更低）。
- 项目类型 `状态` 判定：`未在构建`（检测到构建锁未持有）、`正在构建`（锁被持有）、`未知`（无法取得锁信息）。「活跃/空闲 N 天」只基于产物 mtime，不作为自动清理依据。

## 3. 开发生态优先级与规则表（R0 规格 12.6 全量评估）

> 阶段：R2 首发（Rust/Node/Go/Python/Swift/Xcode Worktree 相关），R4 扩展，R5 磁盘相关；「全局缓存」= 不在项目目录内、需单独发现与维护（用户级）。

| 生态 | 项目识别依据 | 产物目录/全局缓存 | 官方清理命令 | 可直接删除？（条件） | 需工具链/网络/离线影响 | 可能含用户数据？ | 运行状态依赖 | 阶段与策略 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **Rust (Cargo)** | `Cargo.toml` + `cargo metadata --no-deps`（workspace/members/targets/profiles）；`build_directory`、自定义 target-dir | 项目：`<target_dir>/<profile>/{incremental,.fingerprint,build,deps,examples,doc}` + `<triple>/<profile>`；全局：`~/.cargo/registry/{cache,src,index}`、`~/.cargo/git/{db,checkouts}`、`~/.cargo/bin`（工具链！） | `cargo clean`（**不调用**：整删含用户文件）；`cargo cache` 第三方 | 已识别产物子目录（A/B，见 `rust-cleanup.md`）：incremental/旧指纹 = A；deps/build = B | 重建需本地 toolchain（已装）；deps 重建不需网络若 registry 仍缓存，清 registry 后需网络；工具链 `~/.cargo/bin` 永不碰 | `target` 可能有人手动放入文件 → 未知文件保留；`~/.cargo/credentials*` 永不碰 | 构建中 → `.cargo-lock` flock Blocked；Cargo 编译器进程检测辅助 | **R2 首发**（详见 `rust-cleanup.md`） |
| **Node.js** | `package.json`（+ lockfile：package-lock/pnpm-lock/yarn.lock/bun.lock） | 项目：`node_modules`（pnpm `.pnpm` 硬链接到全局 store）、`.next`/`.nuxt`/`.turbo`/`.cache`/`dist`/`build`/`coverage`（需框架上下文）；全局：pnpm store（`pnpm store path`）、npm `_cacache`、yarn cache、bun cache | `pnpm store prune`（不调用）；`npm cache clean`（不调用） | `node_modules`：B（可重建但需网络/lockfile 一致）；pnpm 硬链接 → 释放估算按 inode 去重，store 仍引用时≈0；`dist/build` 仅上下文确认（可能有用户构建产物要交付 → 需确认） | 重装需网络（离线不可用）；store prune 离线可用 | `node_modules/.cache` 可能含构建内容；`.env` 在项目根不碰 | 运行中 dev server（node 进程 cwd=项目）/ 构建中（读锁？无标准）→ 无法可靠检测 → 默认不删仅用户确认；`.pnpm` 加锁? 无 | R2 |
| **Go** | `go.mod` | 项目：`bin/`（规则表，可能交付 → 需确认）、`vendor/`（除非明确 vendored 可重建，默认保留）；**全局**：`go env GOCACHE`（build cache，默认 `~/Library/Caches/go-build`）、`GOMODCACHE`（`~/go/pkg/mod`）、`GOPATH/bin` | `go clean -cache -testcache`（可展示，不自动调用）；`go clean -modcache` | Go build cache = A（`go clean -cache` 等价语义，可重建）；模块缓存 = C（需网络重新下载）；项目内无大量产物默认 | build cache 重建需编译（无网络）；modcache 需网络 | `GOPATH/bin` 可能是用户安装的工具（默认不清理，或列 C/需确认）；`vendor` 保留 | 编译中（go 进程）无锁文件标准 → 无法精确检测 → 不自动；仅 build cache 安全到期 | R2（build cache + GOMODCACHE 作为全局项） |
| **Python** | `pyproject.toml`/`requirements.txt`/`setup.py`/`setup.cfg`/`Pipfile`/`poetry.lock`（不凭任意 `.py` 识别——Kondo 教训） | 项目：`.venv`/`venv`（内可能有用户手动安装包、本地 editable 包、Jupyter 数据）、`__pycache__`、`.pytest_cache`、`.mypy_cache`、`.ruff_cache`、`.tox`、`.nox`、`*.egg-info`；全局：pip cache（`~/Library/Caches/pip`）、uv cache（`~/Library/Caches/uv`）、conda pkgs（`~/anaconda3/pkgs`? 需检测） | `pip cache purge`、`uv cache clean`（不自动调用） | `__pycache__`/pytest/mypy/ruff cache = A；`.venv` = B（可重建但需网络+依赖解析、可能含本地包）；pip/uv cache = C | `.venv` 重建需网络（lockfile）；离线不可用；全局 cache 需网络 | `.venv` 可能含用户脚本/notebook 数据 → 仅清除整个 venv 前提示；`__pycache__` 可能嵌 .pyc 无需用户数据 | 运行中 Python 进程/notebook → 无锁；venv 被 IDE 解释器使用 → 只提示，默认用户主动 | R2（__pycache__/cache 目录 A；venv B） |
| **Java (Gradle)** | `build.gradle(.kts)`/`settings.gradle(.kts)` | 项目：`build/`、`.gradle/`、子模块 `build/`；全局：`~/.gradle/caches`、`~/.gradle/wrapper/dists`、`~/.m2/repository` | `gradle clean`（不调用） | 项目 `build/`+`.gradle/` = B；全局 caches = C（需网络）；wrapper dists = C | 需网络重新下载（离线不可用）；wrapper 下载大 | 项目 `build/` 可能含签名的发布物/报告 | Gradle daemon 可能持有项目缓存 → 检测 `gradle` 进程 cwd/daemon 未知 | R4（项目级）；全局 R5 |
| **Java (Maven)** | `pom.xml` | 项目：`target/`；全局：`~/.m2/repository` | `mvn clean`（不调用） | 项目 `target/` = B；全局 repository = C | 网络 | target 含 jar/报告，可能交付 | 运行中的 Maven 无标准锁 | R4 |
| **Swift (SwiftPM)** | `Package.swift` | 项目：`.build/`（源码依赖 checkout 在 `.build/checkouts` 或 `SourcePackages`）、`Package.resolved`（保留！） | `swift package clean`（不调用；不全删 .build） | `.build` = B（可重建，需网络拉依赖若 cache 无） | 需网络（依赖拉取）；离线不可用 | `.build` 一般仅构建产物；可能含用户脚本生成的产物 | `swift build` 进程/无标准锁 → 未知，不自动 | R2（较安全 B） |
| **Xcode** | `*.xcodeproj`/`*.xcworkspace`/`Package.swift` + `~/Library/Developer` 全局 | **全局**：`~/Library/Developer/Xcode/DerivedData`（A/B：可重建）、`~/Library/Developer/Xcode/Archives`（**永不自动**：交付归档/符号化）、`~/Library/Developer/Xcode/iOS DeviceSupport`（C：可重新连接生成）、`~/Library/Developer/CoreSimulator/Devices`（模拟器设备数据！D/E 需逐项/不清理）、`~/Library/Developer/Xcode/UserData`（用户片段 → 保护）、`~/Library/Caches/com.apple.dt.Xcode`（A） | `xcodebuild clean`（不调用）；删除 DerivedData 常见可重建 | DerivedData = B（需重编译，无网络）；DeviceSupport = C；**Archives/UserData/模拟器设备 = 永不默认** | DerivedData 重建不需网络（依赖已解析）；设备支持重新连接设备生成 | Archives 含 dSYM/发布包（不可再生）；模拟器含测试数据/App 数据 | Xcode 运行中 → DerivedData 可能正在写入 → 仅提示/需退出 Xcode 才清 DerivedData；`xcodebuild` 进程未知 | R2（DerivedData 为用户级 B，提示退出 Xcode；Archives 永不默认） |
| **Android** | `settings.gradle(.kts)`+`AndroidManifest.xml`/`local.properties`；全局 `~/.gradle`、`~/Library/Android/sdk` | 项目：`build/`、`app/build/`、`.gradle/`；全局：Android SDK（**工具链，永不清理**）、AVD 模拟器镜像/数据（`~/.android/avd` **D/E 永不默认**）、Gradle caches | `./gradlew clean`（不调用） | 项目模块 `build/` = B；SDK/AVD 不自动 | 重建需网络/Gradle（依赖缓存在全局）；SDK 缺失需重装 | AVD 含模拟器用户数据/快照 → 永不默认；`local.properties` 永不碰 | Gradle daemon 可能占用；AVD 运行中不可清理 | R4（项目 build）；AVD R5 仅展示 |
| **Docker** | 非项目目录：`docker` CLI 存在、`~/.docker`、`Docker.raw`/`Docker Desktop` 数据；项目 `Dockerfile`/`compose.yaml` | 全局（容器运行时数据）：Docker Desktop 的 `Docker.raw`（虚拟磁盘，**永不自动**）、images/containers/volumes/build cache（用户数据卷不可默认；build cache 可重建但需 Docker daemon 权限：`docker system df` 只读） | `docker system prune`（危险，不调用；仅展示命令，由用户自行运行）；`docker builder prune` | 不直接删除文件（Docker.raw 是不可解析的 VM 磁盘；删文件=毁所有容器/卷）；仅提供只读占用统计（`docker system df --format json` 若用户已装且 daemon 运行）与引导 | 重新拉镜像需网络 | volumes 含数据库/项目数据 → 永不自动；镜像可能含私有构建 | Docker daemon 运行状态（CLI 可查） | R5 仅只读提示 + 引导；**不自动清理** |
| **Electron** | `package.json` + `electron-builder.yml`/`electron-builder.json`/`forge.config`；`devDependencies.electron` | 项目：`dist/`、`out/`、`release/`、`.electron-builder`/`electron-builder` 下载缓存（全局 `~/Library/Caches/electron`、`electron-builder` cache）；已构建安装包可能为交付物 → 需确认 | — | `dist/out` = B（可能有交付物 → 需确认）；全局 electron 下载 cache = C | 下载 cache 需网络 | `dist` 可能含签名安装包/发布物 → 不默认 | 构建中无锁 → 未知 | R4/R5 |
| **C/C++ (CMake)** | `CMakeLists.txt` | 项目：`build/`、`cmake-build-debug/`、`cmake-build-release/`、`out/`（命名约定 + 存在 `CMakeCache.txt` 才能确认是 CMake build 目录） | `cmake --build build --target clean`（不调用） | 仅当 `build/CMakeCache.txt` 存在（上下文确认）= B；否则仅展示 | 重建需工具链；依赖可能需网络（FetchContent） | build 目录可能含用户 Copy 的文件；只删已识别 | 构建中无锁 → 未知 | R4 |
| **Flutter (Dart/Pub)** | `pubspec.yaml` | 项目：`.dart_tool/`、`build/`、`.flutter-plugins`（生成物）；全局：`~/.pub-cache`（C：需网络重新拉包） | `flutter clean`（不调用） | `.dart_tool`/`build` = B；pub-cache = C | 需网络 `pub get` | build 可能含打包产物；pub-cache 可能含全局安装的 CLI 包 → 默认不选 | 无标准锁 | R4 |
| **\.NET** | `*.csproj`/`*.fsproj`/`*.sln` | 项目：`bin/`、`obj/`；全局 NuGet 缓存 `~/.nuget/packages`（C） | `dotnet clean`（不调用） | `bin/obj` = B（`obj` 含生成文件可重建）；NuGet cache = C | 需网络还原包 | `bin` 可能含发布产物 | 无标准锁 | R4 |
| **Homebrew** | 非项目：`/opt/homebrew`（或 `/usr/local`）、`brew list` | 全局下载缓存 `~/Library/Caches/Homebrew`（A/C：可再生，C 需重新下载）、旧版本/未使用依赖（`brew autoremove` 危险：可能移除用户认为需保留的库 → 不自动）、`brew cleanup`（旧版本/下载缓存） | `brew cleanup --prune=all`（不调用；展示命令引导用户运行） | 下载缓存目录（`~/Library/Caches/Homebrew/downloads` 等）可按规则 A/C 评估；已安装 formula/cask 永不自动 | 下载 cache 可重新下载（需网络） | Cellar 下的包是用户安装成果 → 永不清理；Caskroom 应用不自动 | brew 运行中无锁 | R5 仅下载缓存/只读状态；不执行 brew 命令 |

**全局开发缓存（用户级，不属于任何项目）汇总**：Cargo registry/git cache（`~/.cargo`，C，需网络重下；`~/.cargo/bin`、credentials 永不碰）、Go GOCACHE/GOMODCACHE（A/C）、pip/uv cache（C）、npm/pnpm/yarn/bun store/cache（C；pnpm store prune 不调用）、Gradle/Maven cache（C）、Xcode DerivedData（B，R2 纳入为全局开发缓存）、Homebrew 下载缓存（C）。R2 先接 Cargo（`~/.cargo/registry/cache` 仅 C 不默认；`~/.cargo/registry/src` 可能含用户修改？默认不动）；其余 R4/R5。

## 4. 清理策略与安全约束

- **默认勾选（R0.1）**：R1 仅经结构校验、满足锁与保护条件的 Rust `incremental` 单元可默认建议（用户仍可取消，直接删除前确认）；`.fingerprint`/`deps`/`build`/`doc` R1 仅统计不清理；其他生态 R2+；C 类全局缓存默认不选。
- **绝不清理**：源代码、`.git`、`node_modules/.bin`?（属于 node_modules 整体）、lock 文件（package-lock/pnpm-lock/Cargo.lock/go.sum/pubspec.lock/Package.resolved）、`~/.cargo/bin`、`~/.cargo/credentials*`、Android SDK、AVD 数据、Xcode Archives/UserData/模拟器设备、Docker.raw/volumes、数据库目录、`.env`/密钥、worktree 主工作树。
- **文件身份与构建状态**：详见 `product/rust-cleanup.md` §4（持锁删除、锁缺失/替换/未验证/共享/构建中/未知均保守阻止）；其他生态无标准锁 → 只展示/不自动清理；若无法确认在构建 → 不自动。
- **删除前复核**：目录 `(dev,ino) + newest_mtime + 文件/目录计数`；新增/修改 → skip；递归内挂载点 → skip；未知文件保留（不整删 profile 根/不整删 `build/` 含未知）。
- **不执行**：`cargo clean`、`npm`/`pnpm`/`gradle`/`xcodebuild`/`flutter` 命令、任何项目 hooks（build.rs、npm postinstall 等）；只读 `cargo metadata`、`go env`、`git status` 等白名单只读命令。
- **Monorepo 边界**：子项目/成员产物合并显示在父项目下；清理由顶层项目选择后按成员路径分别建 PlanItem（每个目录独立复核）；共享 target（Cargo workspace 根）只出现一次。

## 5. 为什么不用 Kondo 的规则模型（结论）

- Kondo 是硬编码枚举 + 单层标记命中即停 + `remove_dir_all` 永久删 + 无测试；`Python` 凭任意 `.py` 误判、不支持 Go/Xcode/Android，`-L` 可越界。
- MuxLayer 采用：数据驱动标记表 + 每生态专用检测器（需要 manifest/上下文时用 Rust 模块）+ 统一计划/复核/执行；仅参考其生态清单覆盖面的思路（MIT，若直接采用规则文本需保留声明；我们重新编写规则并加测试）。
- 不引入 `kondo-lib` 作为依赖（REJECT）；不复制其代码。

## 6. R1 开发者批量清理 UX（R0.1 补齐）

- **开发根目录**：添加（系统目录选择器/预设示意）、多根、移除、排除、保护、重新扫描、最近扫描时间；不默认递归整个个人目录。
- **项目列表字段**：复选框、项目名称（可展开详情）、路径、类型/语言、总占用、构建产物、可清理（当前规则估算）、最近活动（证据 mtime）、状态（使用中/空闲/正在构建/受保护/未知/无可清理）；窄窗口可隐藏次要列但不可挤压字体。
- **排序/筛选**：总占用/可清理/构建产物/最近活动/名称；语言；状态；搜索名称或路径；仅可清理；仅受保护；清除筛选；输入焦点保持、状态在详情关闭后保留。
- **批量选择**：单选/多选/当前筛选全选/取消全选/半选；仅全选可清理对象，受保护/构建中/未知/共享/clean 不可通过父级绕过；筛选隐藏已选项必须显示「另有 N 个已选…」并可查看/取消，隐藏项仍进入计划；底部操作栏显示已选项目数、清理对象数、预计释放、跳过/受保护数量、取消选择、查看清理计划；零选择禁用，不遮最后一行数据；执行前复核只跳过/缩小。
- **项目详情**：右侧 Inspector（总占用构成：源码/构建产物/依赖/其他；可清理；保护内容；清理影响与活动证据；技术详情折叠；进入 Rust/Worktree）；关闭后保留搜索/排序/筛选/滚动/选择。
- **批量计划/结果/历史**：多项目统一计划快照（弹窗列逐项项目/金额/动作），确认后执行结果与历史一一对应，列表与统计刷新；部分失败/跳过项保留且不计释放。
- 原型行为验收：R0.1 真实浏览器测试 `DEV-01`–`DEV-12`、`NEG-*`、`R1-02`；截图 `09`–`12`、`36`。
