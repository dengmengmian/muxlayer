# R2.1 最终候选、本地 main 集成与临时资源清理

## 1. 最终工程身份

| 项 | 值 |
|---|---|
| 仓库 | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer` |
| 初始 main HEAD / tree | `05b822a00bac061447af1c997329fc991a0689f3` / `5dfd14c006415349f898c0f483433ed8999e60c8`（开发期间无其他任务提交到 main） |
| 开发分支 | `cleanup-center-r2-1`（本地，未 push；集成后已删除） |
| 开发提交 | `b8962e6` 加固探针与工具链保护；`808edad` Cargo 1.90/固定工具链/归属/工作树分类；`1243abd` 并行/流式/快照/局部刷新；`2219584` 前端流式/历史/刷新/工作树；`a103ca8` 旧版 CGU/未构建项目/快照失效；`f829f57` 审计修复；`fe99c6b` R2.1 文档 |
| 最终候选代码提交 / tree | `f829f57f4cfa2051b52cc6f6b27dcbe2d1e74825` / `2c3cad325b0b0c2ee8f563e4b1a073485bd01d61` |
| 最终 main 代码+首版文档提交 / tree | `fe99c6b76b7ff2292e148d1825594d97e6b6ba88` / `628f55ac477396c42aa2be8c9e26cf2eabfc7cf6`（最终 main 在其上仅追加本 `integration.md` 的提交；实际最终 HEAD/tree 以 `git rev-parse main` 与最终交付报告为准） |
| 候选→最终 main 差异 | 仅 `docs/cleanup-center/r2-1/*.md` 12 个文档文件；所有代码/配置/测试字节一致（`git diff --name-only f829f57..HEAD`） |
| 集成方式 | 本地 `git checkout main && git merge --ff-only cleanup-center-r2-1`（fast-forward，无冲突） |
| 最终工作区状态 | 跟踪文件 clean；仅忽略目录下保留本地证据 `docs/dev/cleanup-center-r2-1/{progress.md,evidence/**}` |
| 构建命令 | `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r2-1-lab pnpm tauri build --debug --bundles app` |
| Desktop 可执行文件 | `src-tauri/target/debug/bundle/macos/MuxLayer.app/Contents/MacOS/MuxLayer`，SHA-256 `8da52939e8ab4576330f88895e8de5c4d0b2b8e35c070c94949b866b19f0bb6c`（build4，构建于代码树 `f829f57`，与最终 main 代码完全一致） |
| 前端/后端/策略版本 | 前端由 `pnpm build` 生成到 `dist`，进程内嵌/加载；`CLEANUP_SCANNER_VERSION = "r2.1-1"`；SQLite 新增迁移表 `cleanup_scan_snapshots`（`id=1, saved_at, scanner_version, rules_fp, roots_json, scan_id, snapshot_json`）；`rules_fp` 现含 keep_days + 用户保护规则 |
| 工具链兼容矩阵 | Cargo 1.90.0（legacy target 布局）/1.94.0/1.95.0/1.98.0 真实开放；其他只读 |
| 测试 Profile | 隔离 lab `HOME=/tmp/.../lab/home`、`RUSTUP_HOME=~/.rustup`（只读）、独立 `CARGO_HOME`、Desktop 数据 ID `com.mengmian.agentgate.cleanup-r2-1-lab` |
| 未做 | 未 push、未建远程 PR/Tag/Release、未替换 `/Applications/MuxLayer.app`、未修改用户工具链/默认版本/override、未对真实项目执行清理或删除 |

资源构建说明：Tauri 打包命令因缺少 `TAURI_SIGNING_PRIVATE_KEY`（updater 正式私钥）退出码 1；`Finished dev profile`、前端 `vite build`、`.app` 本体生成成功并实际运行。未修改 updater 公钥、未伪造密钥。

## 2. 集成后验证（main 代码树 `fe99c6b`，与最终 main 代码完全一致）

由于 final main 与候选仅差文档、代码 tree 字节一致，精确对应的 build4 完整 lab/真实只读证据可复用；主 Agent 在 main 上仍执行：

| 验证 | 结果 | 证据 |
|---|---|---|
| `git diff --name-only f829f57..HEAD` | 仅 docs/cleanup-center/r2-1 12 文件 | 命令输出 |
| `git diff --check` | 干净 | 命令输出 |
| `cargo test -p muxlayer-cleanup` | 92 项全绿（14 个测试二进制） | 命令输出；与 build4 候选完全对应 |
| binary SHA | 与 build4 完全一致 `8da529...` | `shasum -a 256` |
| Desktop 启动/退出 | build4 lab 实际启动运行、清理中心操作、杀进程退出（代码树一致） | `lab-final-scan.png`；lab 进程已停止 |
| 首次/历史/过期/流式结果 | build4 lab 实际启动恢复旧快照→过期横幅→重扫流式→结果；真实目录 build4 重扫历史过期→流式→完成 | 截图 `lab-final-scan.png`、`real-stale-after-upgrade.png`、`real-scan4-streaming.png`、`real-readonly-final.png` |
| Rust Incremental/深度真实清理+重建 | 隔离 4 版本 core 真实测试 + build3 Desktop 1.90 清理重建 + 跨生态 Rust debug/release 清理重建 | validation.md / rust.md |
| Worktree 可再生产物预清理→移除→分支保留 | core 最终代码真实 test（`worktree_remove_test` 9 项）+ build3 Desktop 实际移除 wt-merged/wt-regen；build4 UI 新分类保护展示 | worktree.md / validation.md |
| `.env`/密钥保护 | core `.env` 清理后完好仍阻止；build4 UI `wt-merged-env` protected 阻止展示 | 同上 |
| Node.js / Go / Python 清理与恢复 | build3 Desktop 实际清理/重建；核心测试最终代码回归 | validation.md |
| 跨生态选择/去重 | build3 实际计划 5 项/执行完成；accounting 去重模型最终快照核对 | validation.md / accounting.md |
| 执行取消 | build3 实际 UI 取消慢清理保留未执行项；核心取消测试 | validation.md |
| 历史记录与重启 | build3 杀进程恢复；build4 因规则指纹变更显示 stale 只读；SQLite store 测试 | validation.md |
| 原有关键模块冒烟 | Tauri 启动/清理命令注册/迁移/SQLite/前端路由、Cleanup store tests；未运行全量 2213 src-tauri 测试（PARTIAL，见 gates） | 命令输出 |

## 3. 临时资源清理台账

### 本轮创建并已清理

| 资源 | 处理 |
|---|---|
| `/tmp/muxlayer-cleanup-center-r2-1-lab`（隔离 lab 工程、HOME、Desktop Profile、截图临时树） | `rm -rf` |
| `/tmp/muxlayer-r2-baseline`（R2 历史候选 b812158 git worktree，含 bench 示例与 release target） | `git worktree remove --force` + `git worktree prune`；确认 `git worktree list` 无此项 |
| `/tmp/r2-1-bench`（10k/100k/1m/mixed-lab 合成压力数据） | `rm -rf` |
| `/tmp/r2-1-toolchain-lab`（隔离工具链实验工程/锁实验） | `rm -rf` |
| `/tmp/r2-1-tools`（AX 自动化二进制、日志、临时脚本） | `rm -rf` |
| `/tmp/r2-1-tauri-build.log`…`build4.log` | `rm -f` |
| `/tmp/rustmod.fixed.rs` | `rm -f` |
| `~/Library/Application Support/com.mengmian.agentgate.cleanup-r2-1-lab`（真实 HOME 下隔离分析 Desktop 数据） | `rm -rf`（快照已提取到本地忽略证据） |
| 本地开发分支 `cleanup-center-r2-1`（已合并） | `git branch -d`（安全删除，显示原指向 fe99c6b） |
| `docs/dev/cleanup-center-r2-1/tools/setup-lab.sh` | `rm -rf tools` |
| 本轮启动的 lab/真实分析 Desktop 进程 | 已停止；最终 `ps` 仅剩用户自己的 `/Applications/MuxLayer.app` 进程（未触碰） |
| 测试用临时目录（`tempfile::TempDir`）与工具链隔离 build dirs | 测试结束自动清理 |

### 明确保留

| 对象 | 原因 |
|---|---|
| `docs/dev/cleanup-center-r2-1/evidence/real-r2-1-snapshot*.json` | 真实目录只读分析原始快照（含完整路径，仅本地忽略，不纳入版本库/不上传） |
| `docs/dev/cleanup-center-r2-1/evidence/toolchain-before.txt` / `toolchain-after4.txt` | 工具链未变证据 |
| `docs/dev/cleanup-center-r2-1/evidence/user-tree-before*.txt` / `after*.txt` | 用户目录只读元数据对比原始证据（含路径，仅本地忽略；体量较大，后续可由用户按需删除） |
| `docs/dev/cleanup-center-r2-1/evidence/screenshots/*.png` | 正式 Desktop 截图 |
| `docs/dev/cleanup-center-r2-1/progress.md` | 长任务连续性台账 |
| 正式 tracked 文档 `docs/cleanup-center/r2-1/*.md` | 本轮交付 |
| 其他任务的 `/tmp/muxlayer-cli-arm`、`/tmp/muxlayer-release-assets`、`/tmp/muxlayer-runs.tsv`、`/tmp/muxlayer-t-*` | 非本轮创建，未触碰 |
| 既有 worktree `/Users/mengmian/Develop/app/dengmengmian/MuxLayer-release-2.0.23`、分支 `release-v2.0.23` | 非本轮创建，保留 |
| `/Applications/MuxLayer.app` 与用户正在运行的真实进程 | 未替换、未停止 |

### 清理后状态

- `git worktree list`：仅主仓库、既有 `MuxLayer-release-2.0.23`；无 R2.1/baseline 临时 worktree。
- `git branch --list`：`main`、既有 `release-v2.0.23`；`cleanup-center-r2-1` 已删除。
- 隔离 app data 目录已不存在；`/tmp/r2-1*` 与 lab 临时目录不存在。
- 未单独计量临时资源释放字节（合成压力目录/基线 release target 大小未汇总前已删除，不伪造数字；`df` 清理前可用约 172 GiB，主要空间由用户外部构建占用）。
- 用户真实工具链 `~/.rustup/toolchains`、`stable` 链接、`settings.toml` 与基线一致；用户真实项目/缓存/Worktree/分支未被本轮删除或修改；未 push/发布。