# R2.1 正式产品验收与跨功能回归

## 1. 实际应用身份

- 仓库：`/Users/mengmian/Develop/app/dengmengmian/MuxLayer`
- 构建方式：`MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r2-1-lab pnpm tauri build --debug --bundles app`（每轮本地调试构建；仅用于隔离数据目录 ID，不修改正式安装）
- 正式 `.app`：`src-tauri/target/debug/bundle/macos/MuxLayer.app`（真实 WKWebView + 正式前端 + Rust 后端）
- 最终候选代码提交：`f829f57`（tree `2c3cad325b0b0c2ee8f563e4b1a073485bd01d61`）；最终 build4 可执行文件 SHA-256 `8da52939e8ab4576330f88895e8de5c4d0b2b8e35c070c94949b866b19f0bb6c`
- 构建退出码：Tauri 打包命令因缺少 updater 正式签名私钥退出 1（`TAURI_SIGNING_PRIVATE_KEY`）；Rust 编译、前端 `pnpm build`、`.app` 本体生成成功并在本地实际运行；未伪造密钥、未替换 `/Applications/MuxLayer.app`、未上传/发布。
- 环境：macOS 27.3.1 arm64；Node v25.2.1/pnpm 11.27.1；Rust/Cargo 1.95.0（stable→1.95.0），已装 1.90.0/1.94.0/1.95.0/1.98.0；Go 1.26.0；Python 3.9.6。

## 2. 隔离 Lab 与真实 Desktop E2E

Lab：`/tmp/muxlayer-cleanup-center-r2-1-lab`（HOME 隔离、`RUSTUP_HOME` 只读真实工具链、独立 `CARGO_HOME`、独立 Desktop 数据目录 `$LAB/home/Library/Application Support/com.mengmian.agentgate.cleanup-r2-1-lab`）。真实删除仅发生在此临时目录；用户真实 `~/Develop/app` 只读。

执行轮次：
- build2/build3（提交 `a103ca8` 及之前）：完整 E2E 主要流程（下表中标注 build3）。
- build4（最终提交 `f829f57`，审计修复后）：重新编译 `.app`，在隔离 lab 重新启动、恢复旧快照（因规则指纹升级正确显示过期只读横幅）、重新完整扫描（20 项目/23 可查看、Worktree 面板 showing 9 linked/2 protected/3 review/2 prunable/0 removable）、流式“正在分析项目”与最终结果（`lab-final-scan.png`），并重新扫描真实目录（见第 3 节）。审计修复触及的 core 行为通过 `cargo test -p muxlayer-cleanup` 全部测试与真实工具链测试回归；未重做全部 18 条 UI 脚本（如实标注）。

| E2E | 验收内容 | 状态 | 证据/说明 |
|---|---|---|---|
| E2E-01 | 首次进入：空 Profile 无虚构数据、不自动扫描 Home | PASS（build3+4） | 隔离 Profile 首次进入空状态；build4 启动恢复现有快照只读 |
| E2E-02 | 原生 NSOpenPanel 选目录、第二目录、重复识别、移除配置 | PARTIAL | 原生面板实际选择 `/private/tmp/.../root` 成功（`dialogpath` Swift 工具，frontmost guard）；第二目录 `/root2` 通过路径添加并持久化（重启后显示“2 个开发根目录”）；重复目录提示与移除配置仅代码/后端校验，未单独走完整 UI 复验 |
| E2E-03 | 多项目扫描（Rust workspace/多语言/多仓库/worktree）、流式、取消、重扫、去重 | PASS（build3）；build4 重扫 | 流式骨架可见 `正在分析…`、`已有 2388 个项目可查看`；真实目录 381 仓库/19 linked/1548 项目；核心 `r21_scan_io_test` 覆盖流式/取消/scoped |
| E2E-04 | 快照持久化、切页/重启恢复历史、局部刷新、旧计划失效 | PASS | build3 杀进程重启显示“上次扫描保存的结果（时间），仅用于查看”；build4 因 keep_days 规则指纹升级显示新的过期文案；局部刷新 python-app 显示“已于…局部刷新”、root2 刷新拾取新项目；审计修复后 store 清空旧 plan 并刷新 status（单测/类型检查/构建通过） |
| E2E-05 | Rust 轻量清理 + 重建/测试/运行 | PASS（build3） | UI 选择 pinned 1.90 项目 incremental；计划/执行 Completed；二进制保留；用真实 1.90 重建并运行输出 `pinned-190-ok` |
| E2E-06 | Rust 深度清理（debug/release/自定义 Profile/自定义 build-dir/最终二进制/批量重建） | PARTIAL | build3 实测 pinned 1.90 的 debug incremental+profile bundle 清理→重建成功；跨生态批量 Rust debug/release 重建成功；自定义 target/build-dir 由核心测试与 scan 逻辑覆盖，未在最终 build3 UI 完成全部自定义 profile 清理脚本；最终二进制保护在核心与 UI 文件保留中验证 |
| E2E-07 | 固定工具链：已安装/未安装/不兼容/配置变化/无意外安装 | PASS（build3+4+核心） | UI 显示 pinned missing 只读原因；build4 真实目录显示祖先 pin 解析与具体缺失原因；核心真实 1.90/1.94/1.95/1.98 + ancestor/coexisting pin tests 绿；真实扫描前后 rustup 工具链不变 |
| E2E-08 | Worktree 完整移除：已集成→证据→清理 regenerable ignored→复核→移除→分支保留 | PASS（build3）；build4 分类 UI 复验 | lab 实际移除 `wt-merged`（无 ignored）与 `wt-regen`（仅 Rust target），目录与注册移除、分支 `feature-merged`（4f56c8d）/`feature-regen`（8f0e614）保留、主仓库与其他 worktree 完整；审计后核心测试改为完整预清理→重扫→移除并绿；build4 UI 展示 protected/review/prunable 分类正确 |
| E2E-09 | Worktree 强制保护：.env/密钥/dirty/untracked/unmerged/detached/locked/main/运行任务/计划后新增 | PASS（build3+核心） | UI `wt-merged-env` 显示 `含受保护的 ignored 本地文件（1）：.env` 阻止；`wt-env`/`wt-unmerged` unmerged；`wt-dirty` dirty；`wt-untracked`；`wt-detached`；核心 tests 覆盖 locked/main/change-after-plan；`.env` 清理构建产物后仍存在且阻止（核心真实测试） |
| E2E-10 | 批量 Worktree（同/跨仓库、保护、失败、取消、分支保留） | PARTIAL | 批量移除未单独 UI 脚本；核心 prune 范围/单仓库多注册与混合计划拒绝测试通过；分支保留由单独移除测试验证 |
| E2E-11 | Node.js node_modules/项目缓存清理、离线恢复、源码锁完整 | PASS（build3） | `.next/cache`+`node_modules` 清理完成，源码/`package.json`/lock 未变；`npm install --offline` 后 `node test.js` 输出 `node-web-ok dep-ok` |
| E2E-12 | Go 独立 GOCACHE 构建/清理/重建/测试 | PASS（build3） | 全局缓存面板 Go Build Cache 66MB 官方命令清理→8KB；`go build/test/run` 成功并再生成缓存；用户 Go 环境不受影响 |
| E2E-13 | Python 临时环境 `__pycache__`/venv/保护/重建/运行 | PASS（build3） | UI 清理 venv + cleanable `__pycache__`；`onlypyc/__pycache__/ghost.cpython-39.pyc` 保留；重建 venv 后运行 `python-app-ok` |
| E2E-14 | 全局缓存隔离、只读/官方命令/共享提示/复核/恢复 | PASS（build3） | Go Build Cache 官方清理成功恢复；Cargo/npm/Go mod/pnpm v11 sibling/uv 缺失/DerivedData 显示只读或 unsupported；pip 可清理；真实用户缓存未动 |
| E2E-15 | 跨生态批量清理（Rust+Node+Python） | PASS（build3） | 同批选择 3 项目，计划 5 项（inc/rust debug bundle/rust release bundle/node_modules/python venv）；执行 Completed 5/0/0；Rust debug/release 重建、Node 离线安装测试、Python venv 重建均成功；不同风险文案与历史记录正确 |
| E2E-16 | 执行中取消：部分完成、未执行保留、结果不标 completed、不自动重放 | PASS（build3） | 慢项目 80k 文件清理点击取消：结果“清理已取消 / 另有 1 项已取消”；未选项目 node_modules 80000 文件未动，源码/lock 完整；后端 ExecReport 区分 status/cancelled |
| E2E-17 | 异常与中断：权限失败/目录消失/目标变化/子进程/取消/中断/重启/历史恢复 | PARTIAL | 计划后目录变化真实出现 `目录或内容已变化，已跳过`；杀进程重启恢复历史；核心测试覆盖目录身份变化/计划过期/取消；权限失败与 Git 命令中断未分别走 UI 复现 |
| E2E-18 | 真实开发目录只读分析（A 门禁后） | PASS | 见第 3 节；build4 真实目录只读扫描，未点击真实清理确认 |

## 3. 真实用户目录只读分析（最终 build4）

- 范围：`~/Develop/app`；授权：只读空间/项目类型/Git 基础状态；未删除任何用户项目、缓存、Worktree、分支、工具链；未上传清单。
- 最终快照：`docs/dev/cleanup-center-r2-1/evidence/real-r2-1-snapshot4.json`（本地忽略目录，含完整路径不纳入版本库）；时间 2026-12-29 00:55:45 CST；`durationMs=56081`（UI 运行约 63s）；状态 Completed、`incomplete=true`。
- 结果：1548 项目；381 Git 仓库；400 Worktree 记录 = 381 主工作树 + 19 Linked（6 已集成、13 未知）；总额 387.19 GiB、构建 361.81 GiB、项目可清理 97.23 GiB（4158 候选）+ 全局 142.5 MiB；buildingProjects=0（但外部 Agent 构建在扫描后继续）；metadata_failed=25（vendor/workspace 配置异常）、permissionDenied=7（并发构建期间）、notFound/other=0。
- 工具链不变：扫描前后 `~/.rustup/toolchains` 目录/`stable -> 1.95.0-aarch64-apple-darwin` 一致；`settings.toml` SHA-256 `6e498e...` 与 mtime `Apr 22 21:26:04 2026` 与基线完全一致（`toolchain-before.txt` vs `toolchain-after4.txt`）。
- 用户目录变化核对：`user-tree-before4.txt`（构建前/扫描前，1,094,244 条）→ `user-tree-after4.txt`（1,095,908 条）；新增 7150 / 移除 5486 / 变更 2118。分类：CodeLeveler target 增删 4131/3965/393（其他 Agent 外部 cargo build）；MuxLayer build target 2969/1489/1605 + dist（本轮 build4）；CodeLeveler `docs/dev/extreme-optimization-r1/*`、测试文件（外部任务产出）；dogfood 运行目录（外部任务）；MuxLayer `docs/dev/.../evidence/*`（本轮落盘证据）；`/dengmengmian/src/lib/bindings.ts`（其他任务）；git internals 2 变更由外部活动产生。无路径属于本次扫描器写入；本轮未读取密钥/凭据内容。
- 只读产品行为：未点击任何真实清理按钮；历史快照只读；扫描期间可查看骨架项目；未产生自动工具链安装/切换证据；真实缓存/项目修改为 0（由本轮工具造成）。并发外部构建使真实目录数据在扫描前后持续变化，故最终数值仅代表快照时间点；无法用真实目录验证“字节级零并发变化”，以隔离负控与工具链哈希/源码不变交叉证明。
- 截图：`real-scan4-streaming.png`、`real-stale-after-upgrade.png`、`real-readonly-final.png`、`real-historical-snapshot.png`、`real-readonly-analysis.png`（均在本地忽略证据目录）。

## 4. Visual / i18n / 可访问性 / 响应式

- 实际启动 Tauri Desktop（WKWebView）并截图查看：历史/过期横幅、只读 tooltip、流式项目骨架、Rust/Worktree/Global Caches 页、Worktree 默认 linked-only 与指标条、保护/可再生/未知 tag、清理计划与结果。
- 中文界面文本已逐项检查；新增文案同时提供 zh/en i18n key；`cleanupFormat.ts` 自动化测试 8 项通过，`tsc`、`eslint src --max-warnings=0`、`vitest` 1056 项全绿、`pnpm build` 成功。
- 深色/浅色主题、1440×900/1280×800/1024×768 多窗口尺寸、键盘导航全链路、原生目录选择器取消分支、英文 UI 全页面截图：本轮仅部分人工查看（1440×900 中文 lab/真实页面 + 既有深色样式/可访问性测试），**未生成全部组合的截图**，门禁标 PARTIAL；已知历史问题：`npx eslint .` 因忽略目录历史脚本失败（基线），不是本轮引入。
- 审计修复后本地化规则新增覆盖 pinned/归属校验/deps 结构/主工作树等新后端原因，避免英文界面回退为中文原文；缺 key 场景已补。

## 5. 工程检查与跨功能回归

| 检查 | 结果 |
|---|---|
| `cargo fmt --check` / `cargo test -p muxlayer-cleanup` | core 全部 14 个测试二进制：92 项测试全绿（unit 14 + 各集成测试 78；console 0） |
| `cargo check --manifest-path src-tauri/Cargo.toml` | 无 error/warning（最终） |
| `cargo test --manifest-path src-tauri/Cargo.toml cleanup::` | cleanup store 7 项通过（其余 filtered 无失败） |
| `npx tsc --noEmit` | 通过 |
| `npx eslint src --max-warnings=0` | 通过（`npx eslint .` 基线因忽略目录旧脚本失败，未掩盖） |
| `npx vitest run` | 72 文件 / 1056 测试通过 |
| `pnpm build`（vite） | 通过（Tauri beforeBuild 内执行） |
| `git diff --check` | 干净 |
| 依赖/许可证 | 未新增第三方依赖/清理库；core 依赖仍 serde/serde_json/walkdir/rustix（+测试 tempfile）；无第三方清理业务实现 |
| 跨功能回归 | 本轮修改集中于 cleanup crate/cleanup manager+commands/前端 cleanup 页面与 store/bindings；未改 Agent Gateway/Network Gateway/Model Gateway 逻辑。Tauri 启动/退出、清理命令注册、SQLite 迁移（新增 cleanup_scan_snapshots）已通过真实运行；未运行全量 src-tauri 2213 测试与全部后台模块回归（标 PARTIAL，见 final-gates） |
| `examples/scan_bench.rs` | 已从最终代码移除（本轮基准证据归档于 performance.md 与本地结果） |

## 6. 遗留与诚实限制

- 真实目录扫描 56–65s，未稳定 ≤60s；峰值 RSS 最终未单独采样。
- 最终 build4 未重跑全部 build3 UI 脚本（差异集中在后端归属/保护与 store/i18n；已用 core 真实测试与 lab/真实重扫覆盖）。
- src-tauri debug bundle（~30+ GiB 可重建产物）因 stale 新格式 CGU 无当前硬链接证据被保守阻塞；CodeLeveler debug deps（~233.8 GiB）因未归属文件/符号链接阻塞；需后续轮次以更强证据开放。
- 无锁/workspace node_modules、`.venv` 等需重装资产不再直接随 Worktree 删除（必须先独立清理再复核）。
- Worktree `git worktree remove` 最终检查与 Git 执行间存在极小上游竞态窗口，不能承诺绝对原子安全。
- 管理器中新增 config_epoch 并发失效路径无直接单测（无 AppHandle 测试支架），由核心逻辑、前端 stale 状态和实际重启过期表现验证。
- 局部刷新合并后的 stats/duration 记录为最近 scoped 刷新（created_at 保留原始），属展示口径限制。
- 未创建远程 PR、未 push、未发布 Release、未进入 R3。