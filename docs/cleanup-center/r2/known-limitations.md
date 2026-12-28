# 已知限制与未验证边界

1. **Cargo 兼容**：真实本机仅装 1.95.0；1.94/1.98 依据能力组合/fixture 测试，未用对应真实工具链全链路重建；1.90、其他/未知版本/含 rust-toolchain 配置项目仅只读；真实目录中最大的若干项目因 Cargo 1.90/固定工具链不能清理。
2. **Windows/Linux**：本轮正式验收为 macOS Tauri WKWebView；进程组使用 Unix rustix API（非 Unix 仅直接子进程 kill）；未宣称跨平台全通过。
3. **签名与发布**：缺 updater 私钥，正式发布打包/公证未通过（app 本体可本地运行）；未替换本机已装正式版、未推送、未发布。
4. **真实用户目录**：只读、不清理；扫描于外部 Agent 并发运行环境（其他项目 cargo test），结果非冻结快照；首次扫描曾触发 rustup 自动安装并已恢复，详见 issue-ledger。真实目录私人明细不纳入 Git。
5. **Worktree 竞态/外部活动**：官方 `git worktree remove` 复核与执行间无法原子阻挡极端并发新写入，依赖 Git 自带拒绝 modified/untracked；外部 Agent 活跃状态无法确认时一律 `unknown`/不纳入推荐；ignored 内容一律阻止（无法安全区分唯一数据与可再生 ignored，即使全部可再生也需用户先清理产物或保留）；本轮未真实测试外部卷不可用物理拔盘场景（仅模拟路径/父目录/挂载规则测试）。
6. **官方命令**：pnpm store prune 按当前解析 Store，多个版本 sibling Store 只读；Go 仅 build cache，Module Cache 只读；npm 缓存/Yarn/uv 缓存只读；pip 官方 purge 仅隔离测试；项目安装脚本从不自动执行。
7. **可选生态**：Yarn/uv 本机未安装；Electron 全局缓存仅单测/隔离（真实 Electron 项目构建未验证）；Swift/Xcode 仅只读报表；未实现 Docker/数据库/虚拟机/卸载/运行时卸载（非本轮范围）。
8. **低风险残余（未修）**：计划期跨选中目标硬链接按 `(dev,ino)` 聚合仍偏保守（执行期 live nlink 正确），可能低估而非高估；deps 内部白名单按结构/命名而非精确 crate 哈希集，恶意构造同名用户文件仍可能被当作产物（仍受 bundle 整体复核/保护规则/用户规则约束）；`start_scan` 未显式拒绝正在执行清理时并发扫描（计划执行前会重新验证，不导致越界删除，但可能展示陈旧竞态状态）；执行前恰过期时未开始项显示 Interrupted 的语义可更精确。
9. **TOCTOU**：最终目录 unlink/rename 极小窗口无跨平台绝对原子接口，采用 fd-relative + no-follow + 精确快照 + 空目录复核降低风险，不宣称绝对安全。
10. **测试覆盖**：E2E-15 逐键 Tab 全链路人工走查、Rust 标准/自定义模式各自独立完整 E2E、跨语言混合批量全部组合、100 万文件压力、R1 历史二进制直接性能对比未完整执行；已由单测/隔离实测/最终 app 扫描部分覆盖并明确标 PARTIAL/UNKNOWN。
