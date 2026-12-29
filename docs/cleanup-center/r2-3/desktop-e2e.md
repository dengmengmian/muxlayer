# Desktop 验收、视觉与工程检查

## 应用身份

- 正式构建命令：`MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r2-3-lab pnpm tauri build --debug --bundles app --no-sign --config '{"bundle":{"createUpdaterArtifacts":false}}'`
- 最终候选 `646889a` / tree `4e001f1005f48b45e8ff38ed780a7a91475d85ae`：exit 0，2026-12-29T04:43:50Z→04:44:26Z；`.app` `src-tauri/target/debug/bundle/macos/MuxLayer.app`（168.84 MiB）；主二进制 SHA-256 `b127b39ab83769f987b0dde94d9fe3eeee5dde12bd0de7dbedf167464ec956fe`。
- 隔离：`HOME=/tmp/.../lab/home`，App Data=`.../Library/Application Support/com.mengmian.agentgate.cleanup-r2-3-lab`，未触碰 `/Applications/MuxLayer.app` 与正式数据库；真实开发目录通过 UI 加为只读根扫描后移除配置（未清理）。使用自写 Swift AX/CGEvent 工具（`docs/dev/.../tools/r23ui`），非静态 HTML/浏览器 mock。

## 36 场景矩阵（历史 18 + 新增 18）

> 证据：`docs/dev/cleanup-center-r2-3/evidence/desktop/screenshots/` 与 `scenarios/`。checkpoint `e9b6913` 二进制 SHA `2181977c…` 上完成全部 36 场景的首次真实验收；最终候选 `646889a`（SHA `b127b39a…`）上重新执行了受修复影响的 E2E-10/23/29、E2E-18 真实只读、E2E-27 崩溃恢复、E2E-30/36 快照恢复/重启/持久化、跨模块冒烟、工程全套检查。F3 要求所有 36 场景在最终候选重放，未全部重放，故最终门禁 PARTIAL。

| ID | 场景 | 结果/关键证据 |
|---|---|---|
| E2E-01 | 首次进入空态无虚构数据、不扫 HOME | PASS：截图 E2E-01-first-entry-empty；snapshot/history 0 |
| E2E-02 | 原生 NSOpenPanel 选目录、第二目录、重复识别、移除配置 | PASS：原生选择 root-a、手动重复被去重保持1根、添加重叠子根仍51项目、移除配置后574文件逐字节不变、原生 root2 加入变2根、重启保留3根 |
| E2E-03 | 多项目扫描流式/取消/重扫/去重 | PASS：最终二进制真实扫描流式 0.34s 可见取消，root-b 全量 5.5s，取消后显示过期只读并重扫恢复 |
| E2E-04 | 快照持久化、切页/重启恢复、局部刷新、旧计划失效 | PASS：排序(构建/名称/总占用)、搜索 pinned、仅可清理12、详情抽屉；重启只读横幅；root2 局部刷新13ms；规则变化旧计划清空 |
| E2E-05 | Rust 轻量清理 + 重建/测试/运行 | PASS：pinned190 轻量5项868KB Completed，binary/source 保留，真实 1.90 重建运行 `pinned-190-ok`，test pass |
| E2E-06 | Rust 深度清理 debug/release/自定义 Profile/build-dir/批量重建 | PASS：rust-custom customdev 3项620KB（plan关闭零删除），deleted customdev deps/fp，debug/final binary/source不动；`cargo build --profile customdev` 0.41s、`customapp-ok`、debug/test pass |
| E2E-07 | 固定工具链已安装/未安装/冲突/无意外安装 | PASS：pinned190 1.90；rust-missing-pin 1.96 未安装只读原因；rust-pin-conflict 双pin文件保守阻止；toolchains/settings 未变 |
| E2E-08 | Worktree 完整移除：集成→再生 ignored→复核→移除→分支保留 | PASS（checkpoint）：demo-regen-root 1.10MB（1 ignored regen）移除，目录/注册清除，feature-regen-root b8ee1b7 保留，其他 worktree/main 不变 |
| E2E-09 | Worktree 保护 .env/dirty/untracked/unmerged/detached/locked/main/计划后变化 | PASS：UI 列出全部保护原因与详情；计划后修改 README → Skipped/DIR_CHANGED 0删除，历史 PartiallyCompleted 0/1/0 |
| E2E-10 | 批量 Worktree 同/跨仓库/失败/保留分支 | PASS（checkpoint 5项 4completed+1 skipped权限；final 重验 2项 1completed+1failed）；final 干净项移除、失败项 Failed GIT_REMOVE_FAILED、两分支均保留 |
| E2E-11 | Node node_modules/Next cache 清理、离线恢复、源码锁完整 | PASS：2项260KB Completed；package/lock/test/src/deps哈希不变；`npm install --offline` ok、`node test.js` → `node-web-ok dep-ok` |
| E2E-12 | Go 独立 GOCACHE 清理/重建/测试 | PASS：Go Build Cache 66MB/1016文件→228B；official `go clean -cache`；go build/run `go-app-ok 5`/test ok，缓存重建66MB |
| E2E-13 | Python venv/__pycache__/保护 ghost pyc/重建运行 | PASS：2项8.95MB Completed；app.py/pyproject 哈希不变，onlypyc ghost.pyc 精确保留；`python3 -m venv` 重建运行 `python-app-ok` |
| E2E-14 | 全局缓存隔离/只读/官方命令/共享提示/恢复 | PASS：11项检测，Cargo/npm/pnpm/Yarn/Go mod/uv 只读或缺失；Go official clean；pip official purge 4KB；隔离路径全部位于 lab HOME |
| E2E-15 | 跨生态批量 Rust+Node+Python | PASS：3项目6对象10.0MB Completed 6/6，Rust debug/release deps/fp删除、binary保留、Node offline install/test、Python venv重建/run、ghost保留 |
| E2E-16 | 执行中取消部分完成/未执行保留/不自动重放 | PASS：node-slow 50k文件在12389删除后取消：结果“已取消 / 另有1项部分完成”，已清理48.4MB、剩余37611；history files_deleted=12389；2.2s后计数不变 |
| E2E-17 | 异常权限/Git中断/目录变化/重启历史恢复 | PASS：chmod0目录→UI“部分目录无法访问…1处”/snapshot incomplete；计划后rm目标→Skipped DIR_CHANGED/0删除；Git权限失败见 E2E-29（最终修正为 Failed）；重启用崩溃恢复见 E2E-27 |
| E2E-18 | 真实开发目录只读分析 | PASS（final）：UI 真实根只读流式扫描63.3s，真实1542项目/356.26GiB可清理/4409候选/25 metadata failures；未执行清理，config root 移除后目录未动；toolchain hash不变 |
| E2E-19 | Rust 构建单元真实发现 | PASS：mega/rust-units-mixed/rust-cdylib 实际发现 1736/16/2 units；UI 显示验证单元数、证据与原因；删除218文件仅命中验证单元 |
| E2E-20 | 未知文件与合法构建单元混合 | PASS：rust-units-mixed 5 unknown+1 protected +16 units；清理后`.env`、handmade-tool、user-note、escape-link 目标/哈希不变，0新增/修改 |
| E2E-21 | 单元级选择与取消 | PASS：选择 verified build artifacts 1项10.8MB，计划关闭未确认后441 entries 全保持，history 不加；确认后精确删16 units/218文件 |
| E2E-22 | Profile 与构建单元重叠处理 | PASS：residual/blocker 使 Profile 整体不可清理，UI 仅生成 unit asset 行；计划只计单元10.8MB，不重复计 deps stat，删除范围与账目一致 |
| E2E-23 | 硬链接联合清理统计 | PASS（final 重验）：rust-shared 完整构建 15项全部完成；共享块中仅暂留/最后链接计入语义正确；final 文案已修正并经中英测试 |
| E2E-24 | 大规模批量计划 | PASS：mega-ws 1709项计划生成 9.72s/7.89s，dialog汇总2.56GB、确认按钮可用、关闭零删除；后续响应正常 |
| E2E-25 | 大规模真实清理 | PASS（checkpoint）：1709/1709 Completed，2.71GB计入，58564文件删除，残差保留，10.6s后端执行；重建/720 suite ok |
| E2E-26 | 清理中途取消（大规模） | PASS（checkpoint）：855项在约50%取消，445 completed+1 partial+409 cancelled，freed 142MB，无错误状态掩盖 |
| E2E-27 | 崩溃后历史恢复 | PASS（final 重验）：SIGKILL 中 node-slow 33785→28167，重启 RecoveryRequired/Interrupted，不自动续跑；历史页显示“Interrupted / Last run was interrupted” |
| E2E-28 | 并发 Cargo 构建阻止 | PASS（checkpoint）：真实后台 `cargo build` 持锁期间确认3项全部 BUILD_IN_PROGRESS skipped，0删除，target全部保留，构建 rc0 |
| E2E-29 | Git 批量移除部分完成 | PASS（final）：见 E2E-10/Worktree；1 completed+1 failed，reason GIT_REMOVE_FAILED，message Permission denied，0 skipped |
| E2E-30 | 快照恢复与局部刷新 | PASS（final）：重启后恢复只读横幅；窗口0.60s/AX1.41s，点击清理中心后1.00s展示快照；root2 刷新 refreshDurationMs=13ms，UI确认1.32s |
| E2E-31 | 保护规则变化导致计划失效 | PASS：rust-full 生成6项计划，关闭对话框后加保护规则 UI 保存；overview “扫描结果已过期…仅用于查看”，旧计划清空/生成按钮禁用；重扫 rust-full protected/cleanable0；移除规则后恢复cleanable |
| E2E-32 | 多项目选择、切换视图及全局清空 | PASS：选2项目12对象7.30MB底部汇总；切Worktree/Global再回项目作用域不串用；取消选择后全部清空、按钮禁用、无残留勾选 |
| E2E-33 | 清理后重新扫描及空间更新 | PASS：1709项清理后从结果弹窗点重扫4.0s，总占用2.94GB→241MB、可清理2.75GB→191MB（未重建前），统计一致 |
| E2E-34 | 大列表滚动、过滤及搜索 | PASS：55+项目列表点击聚焦后 PageDown y 654→−1056 正常滚动；搜索 mega 2项；语言筛选 Rust 29项；清除恢复55；无横向越界（1024x700 audit bad=0） |
| E2E-35 | 多次连续扫描与清理 | PASS：同 lab 多轮扫描（4.0–4.4s）+ rust-release 再次6项3.29MB清理+重扫4.3s；历史19→20行持续追加，账目一致 |
| E2E-36 | 应用重启、历史及设置持久化 | PASS（final）：浅色/深色/中文/English 切换真实生效并截图；改为深色英文后重启，界面仍英文（localStorage/WebKit持久化），3 dev roots、22条历史、快照恢复；设置页恢复 |

## 视觉/i18n/键盘

- 截图（`evidence/desktop/screenshots/`）：VISUAL 01 设置深色中文、02 清理概览深色中文、03 设置深色英文、04 设置浅色英文、05/06/09 概览浅/深英文、07 1024×700、08 1440×900；所有场景截图带 manifest（scenario/file/ts/candidate_commit/binary_sha256/window_bounds/note/expected/actual）。
- 英文界面核心清理文案来自 i18n 字典与 `localizeBackendText`；最终验证设置页/概览/计划弹窗/结果/历史/Worktree 全英文，无未翻译中文（除输入真实路径/项目名）；新增英文硬链接长文案实际显示完整；1024×700 横向越界按钮0；深色/浅色、窗宽调整无错位/遮挡。
- 键盘：计划弹窗初始焦点在安全“Close”，Tab 循环仅在 Close/Close/Confirm 间不逃逸，Shift+Tab 反向；Escape 关闭弹窗；危险 Worktree 移除确认按钮在勾选确认前 disabled（checkbox 后启用）；Space AXPress 勾选有效。弹窗关闭后 WKWebView AX 未报告焦点恢复元素（仅确认弹窗关闭），作为低优先可访问性观察；未运行完整屏幕阅读器。

## 工程检查与跨模块回归（最终候选 646889a）

| 检查 | 结果 |
|---|---|
| `cargo fmt --all --check` / `cargo check --workspace --all-targets --locked` | exit 0 / 0 |
| `cargo clippy -p muxlayer-cleanup --all-targets --locked -- -D warnings` | exit 0 |
| `cargo test -p muxlayer-cleanup --locked` | exit0，20 个 test binary / 128 tests passed（含新增 worktree 权限分类回归） |
| `pnpm exec tsc --noEmit` / `pnpm exec eslint src --max-warnings=0` / prettier `src/**/*.{ts,tsx,css}` | 0 / 0 / 0 |
| `pnpm exec vitest run` | 76 files / 1092 tests passed（新增硬链接文案回归） |
| `pnpm build` | exit0 |
| Tauri `cargo test --manifest-path src-tauri/Cargo.toml --locked --lib cleanup::` | 7 passed / 2213 filtered；全量 2213 未运行（避免触碰真实配置/外部服务，记为未运行基线） |
| Tauri clippy 全量 | 历史既有 `src/app/commands/network.rs:558` nonminimal_bool 失败，本轮未改该文件；cleanup 范围 0 警告 |
| 跨模块 UI 冒烟（最终二进制隔离实例） | Model paths/Providers/Request logs/Sessions/Agent calls/Extensions(MCP+Skills+Instructions)/Network/Clients/Settings 全部真实打开并有页面内容；SQLite 迁移、重启历史恢复、退出无残留扫描进程；未调用真实付费 Provider/外部消息/真实代理 |
| 依赖/许可证 | 未新增任何 Cargo/npm 依赖；core 仍 serde/serde_json/walkdir/rustix（tests tempfile）；无第三方清理器代码/CLI 包装；未运行 cargo-deny（工作区无该工具/无新增依赖可人工核对 lock 无 diff） |
