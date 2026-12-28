# 问题台账

| 问题 | 首轮失败/现象 | 根因 | 修复 | 最终回归 |
|---|---|---|---|---|
| **真实扫描触发 rustup 自动安装工具链（严重工程事件）** | 首次对真实目录只读扫描时，项目 `rust-toolchain(.toml)` 使 `cargo metadata` 启动 rustup 自动安装多个工具链并破坏默认 stable 链接 | 工具环境覆盖未固定 `RUSTUP_TOOLCHAIN`、未禁用自动安装，cwd/项目链选择可触发 rustup 下载与写 `~/.rustup` | 立即停止真实扫描；清理扫描创建的 4 个工具链并恢复 stable 链接为 1.95.0；产品修复：固定 active toolchain、`RUSTUP_AUTO_INSTALL=0`、`RUSTUP_NO_UPDATE_CHECK=1`，含 rust-toolchain 配置项目只读不清理；核心回归测试；后续真实扫描复核工具链与基线一致 | `cargo --version` 1.95.0、toolchain list 与基线一致；新增测试通过；后续只读扫描未再写工具链。**如实披露：首次扫描违反了“只读无副作用”目标，已恢复并加固，用户真实项目文件未改动** |
| R1 scan 测试旧 cleanable 计数失败 | 测试期望只统计 incremental | R2 语义扩展为 profile/资产 | 更新断言 + 新增 R2 测试 | 核心测试全绿 |
| 硬链接导致完整清理复核误判 DIR_CHANGED | 真实 lab 完整模式清理后部分文件 nlink 变化使快照比较失败 | 快照比较包含 nlink | 比较忽略 nlink，保留 dev/ino/类型/大小等，执行期按 live nlink 记账；新增测试 | Rust 完整清理 9 项通过 + 重建 |
| Python venv 被 pip 内置 cacert.pem 阻塞 | 清理计划跳过 venv | 内置保护规则命中 site-packages/cacert.pem | 仅允许已识别公共 certifi cacert.pem（用户规则优先）；测试 | Python venv 清理+重建通过 |
| 真实 Cargo 1.95 结构未识别 | cleanable 偏低 | dot rcgu、lib*.{rlib,dylib,so,a,d}、<crate>.d、output-*、dSYM 未纳入 | 增加严格结构校验 + 测试 | cleanable 33→58.1 GB |
| pnpm Store 路径随 cwd 变化 | UI/测试路径不一致 | pnpm 读取 cwd package.json packageManager | 探针/命令固定 cwd=HOME；sibling 版本 Store 只读 | 隔离 pnpm prune 测试 |
| PlanDialog 轮询遇一次错误即停 | 临时 IPC 错误后结果不更新 | 轮询 effect 依赖 planError 提前返回 | 连续失败重试+上限；NOT_FOUND 重置 busy | 前端测试/lint/build |
| Worktree 隐藏选择误删 | 取消筛选后仍选择不可见项且详情按钮用错集合 | 选择状态与可见集合未隔离 | 按筛选可见集合全选、隐藏已选提示/一键取消、详情仅清空当前/选择可操作集合 | 最终 app 扫描/AX/截图 |
| 完成后 reason code 映射成 GIT_REMOVE_FAILED | 历史原因错误 | 完成态 code 映射缺失 | 区分 ACTION 类型 code + i18n；历史显示通过 | 前端测试 + 真实移除历史 |
| Prune-only 计划被拒为混合 | 计划生成失败 | `has_worktree_removals` 判非空而非 action | 仅 action==remove 才算移除；prune-only 通过 | 真实 prune 执行 |
| i18n 误删 10 keys | i18n 测试 RED | 清理脚本正则过宽 | 从 HEAD 恢复并只删真未使用 key | 968 前端测试绿 |
| 真实目录扫描“新文件”检查 1815 项 | 扫描期间/后有 mtime 新于扫描开始 | 并发其他 Agent 在相邻项目运行 cargo test，不是本扫描写入 | 核对进程与工具链/项目文件；未强行阻断他人任务；披露真实目录存在外部并发活动，扫描结果为近似快照 | 工具链/仓库未由本轮改动；后续评估只读探测零写入 |
| Electron symlink、探针环境、命令缓存保护、崩溃汇总、复核状态、进程组等独立审计发现 | 见 independent-review | 见 independent-review | 已修复并新增测试 | 核心/Tauri 测试、lint、fmt、最终 app 构建与扫描 |
| 新审计回归两测试首次写入路径错误/编译错 | 0 tests/编译错误 | 编辑路径拼写/String into_os_string | 修正并重跑 | 两新增测试通过 |
| Desktop updater 签名退出 1 | `tauri build --debug --bundles app` exit 1（app 已生成） | 仓库配置公钥但本机无 updater 私钥 | 保持配置不改、不伪造；本地 app 本体验收；发布签名列为已知边界/阻塞发布 | 本地 `.app` 启动/扫描/UI 验收通过 |
