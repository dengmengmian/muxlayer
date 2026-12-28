# 已知限制与未完成边界

| 项 | 现状 | 影响 | 后续方向 |
|---|---|---|---|
| 真实目录扫描时间 | build4 后端 56.1s（UI 约 63s），上次 60.7s；受其他 Agent 并发构建与文件系统缓存波动影响，未稳定 ≤60s | 日常可用但首次全量偏慢 | 对 Cargo metadata/analysis 树快照做项目级增量缓存（需带失效校验，禁止过期缓存授权删除） |
| 峰值 RSS | 最终 build4 未单独采样；仅有 R2 历史 149.4 MiB 与 R2.1 间接观察 | 无法给出正式内存回归对比 | 用 `/usr/bin/time -l` 或运行中 `ps` 采样最终进程 |
| 1M 文件性能 | 合成单项目 1,000,003 文件 R2 15,990ms → R2.1 15,327ms（−4%） | 百万小文件单项目仍约 15s | sizing 与资产归属单遍融合、避免二次树快照 |
| 取消延迟 | 核心扫描取消检查 <800ms 断言；UI 执行取消立即生效；未做扫描取消 ≤200ms 的逐毫秒采样 | 无阻断 | 增加计时测试与 IPC 取消回执时间测量 |
| Profile 清理覆盖率 | 可清理 9 bundle 2.75 GiB；CodeLeveler debug deps 233.78 GiB 因未哈希 `cua_driver_sdk.d`/rlib 与 Swift 产物 symlink 阻塞；src-tauri debug deps ~33.5 GiB 因 stale 新格式 CGU 无当前硬链接证据阻塞 | 大量可重建空间仍只读 | 对非 Cargo 构建脚本产物与 Swift 输出做独立归属/显式白名单；研究新格式 CGU 的强指纹关联（不能只凭文件名/对象头放宽） |
| Worktree 可再生范围 | node_modules（含 lockfile）/Electron/venv 等需重装/联网资产归 unknown，必须先独立清理再重扫移除；仅严格可复现缓存或已验证 Cargo target 直接可再生 | 移除前需多一步清理，较保守 | 可研究 lockfile+packages 哈希验证后把确定可复现的依赖树提升为可再生，但不得降低保护 |
| Worktree remove 原子性 | 最终 live 复核与 `git worktree remove` 之间仍有极小外部竞态窗口；无 `--force`，执行后校验 | 极端并发下 Git 可能失败/跳过，不能承诺绝对原子 | 依赖 Git 官方行为、保留人工复核；不改用递归删除 |
| 刷新统计口径 | 局部刷新后 `stats`/`durationMs` 为最近 scoped 刷新数据，`createdAtMs` 保持原始；errors 采用保守 max + incomplete OR | UI 性能统计不能代表全量重扫 | 分离 full-scan 与 refresh 统计字段 |
| 并发配置失效单测 | manager 无 Tauri AppHandle 测试支架，config_epoch 并发提交逻辑未直接单元测试 | 回归风险由代码评审+前端状态+实测过期表现缓解 | 抽取纯状态机 reducer 做并发测试 |
| 完整 Desktop E2E 复跑 | 18 场景完整脚本主要在 build3 运行；build4 做重扫/快照/过期/Worktree 分类/真实目录复验；部分场景 PARTIAL（E2E-02/06/10/17） | 最终候选未逐条重放所有 UI 边角脚本 | 扩充自动化 E2E 驱动并在最终 main 全量重放 |
| 视觉/可访问性 | 中文 1440×900 实际截图审阅；深色/浅色/多分辨率/英文全页/完整键盘链路未全覆盖截图 | 部分布局未验证 | 增加多主题/尺寸/语言截图回归 |
| 工程检查 | core/frontend/src-tauri cleanup store 测试通过；未跑全量 src-tauri 2213 测试、cargo clippy 全工作区、cargo fmt --check 全仓库、cargo deny/license 全依赖、完整跨模块回归 | 可能遗漏既有模块或依赖问题 | 后续 CI 全量执行；本轮无新增依赖 |
| updater/发布签名 | 缺 `TAURI_SIGNING_PRIVATE_KEY`，Tauri 打包命令退出 1，但 `.app` 本体已生成运行 | 本地研发闭环不受阻；不可正式分发 | 由发布流程提供正式私钥，不改公钥/不伪造 |
| 真实目录外部并发变化 | 其他 Agent 构建 CodeLeveler/dogfood，真实目录在扫描前后持续变化；7 permissionDenied 无法归因到具体文件 | 最终数字代表 00:55:45 快照，不代表当前 | 未来在用户空闲时重扫以对比 |
| R2 历史原始证据 | 无 R2 逐文件身份快照，无法精确回溯重算 26.18/24.53 GiB | 历史修正只能基于报告值+方法解释 | 保留本轮快照 JSON 以支持后续同快照重算 |

# R3 准备度（仅判断，不启动）

- **可直接复用**：受控外部命令边界（proc）、只读探针与工具链保护、保护规则引擎、树快照/fd 安全删除执行器、计划令牌/实时复核/取消、SQLite 历史与快照机制、Worktree 分类/预清理基础、前端清理中心框架与 i18n。
- **需新增**：应用身份/安装来源归属（bundle id、Team ID、签名、pkg receipt、LaunchServices/Spotlight 证据）、应用数据目录映射（Application Support/Caches/Preferences/Containers/Group Containers/LaunchAgents/LoginItems）、卸载残留用户可见审查、应用运行中检测与退出协调、管理员权限边界外的用户目录卸载/恢复策略、官方卸载器/特定应用规则库（自研规则，不复制第三方数据库）。
- **需独立处理的 macOS 系统边界**：TCC 权限、Full Disk Access 禁止自动申请、系统级 LaunchDaemon/LaunchAgent、SIP 保护路径、签名/公证校验、系统更新与 App Store 应用、沙盒容器、外部卷/网络卷。
- **可能影响 R3 的风险**：真实目录扫描仍较慢；29 个旧/固定工具链大 deps 未开放经验可转化为 R3 遗留清理的归属难点；应用数据中大量用户文档/密钥保护需更细分类；外部并发任务活动状态不可观察必须保持保守；发布签名缺失影响分发链路。