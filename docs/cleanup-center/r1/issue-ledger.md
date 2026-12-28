# 问题台账（真实失败 → 根因 → 修复 → 回归）

| # | 问题 / 首轮失败 | 根因 | 修复 | 回归 |
|---|---|---|---|---|
| 1 | 集成测试 `open_dir_chain` 返回 not_directory | macOS `/tmp`、`/var` 为 symlink；测试传入未经 canonicalize 的 TempDir 路径 | 测试基目录 canonicalize；真实 dev roots 存储前 canonicalize | fs_safety/plan 测试全绿 |
| 2 | 真实 lib crate 增量 session 快照失败 `metadata.rmeta` 未知（T2 RED） | 初始白名单只含 `.o`/`.bin`，遗漏 Cargo 1.95 lib 产生的 `metadata.rmeta` | 白名单加入 `.rmeta`（仍拒绝其他未知文件） | cargo_lock_test 真实清理重建通过；fs_safety_test |
| 3 | 实测 freed 与计划 allocated 不一致 | Cargo 1.95 将 `.o`/`metadata.rmeta` 硬链接到 `deps/`（nlink=2），删 session 不释放这些块 | 引入 `reclaimable_bytes`（仅 nlink<=1）与 `shared_hardlink_bytes`；计划/结果/历史/UI 统一口径并显示共享硬链接提示 | plan_execute/scan_rust/cargo_lock/accounting 测试；UI `en-rust-latest.png` |
| 4 | 用户保护 pattern `/.../target` 不匹配后代 | glob 原先只做整路径匹配 | anchored 模式改为前缀匹配并补测试；审计又发现非锚定多段同类问题 | protection_test 10 项（含审计新增 RED→GREEN） |
| 5 | APFS 上创建非 UTF-8 文件名返回 EILSEQ | APFS 不允许任意字节文件名（平台事实） | 测试容忍平台事实并保留防御代码路径 | fs_safety_test 11 项 |
| 6 | 负控测试初版改一个 unit 影响同计划其他 item | 共享计划多 item 导致隔离不足 | 每个负控使用 fresh 项目+scan 单候选 | plan_execute_test 6 项 |
| 7 | `row_to_summary` 读取 items_failed 得到文本 → DATABASE_ERROR | 列索引偏移（新增列后错位） | 依据 SELECT 列表逐列重映射 | cleanup store 4 单测、Desktop 历史读取正常 |
| 8 | 英文界面 Worktree Notes/构建原因/计划结果/历史明细显示中文 | 后端原因中文字符串直接渲染；`localizeBackendText` 规则只翻译前缀不翻译捕获后缀；PlanDialog 结果未走 `reasonText` | 扩展精确表+嵌入 token+单复数；PlanDialog 改用 `reasonText`；Worktree/Rust/Settings 全部本地化 | 新增 `localizeBackendText` 测试、`PlanDialog.test.tsx`（RED→GREEN）；截图 `reload-05/07`、`cancel-history-detail.png` |
| 9 | History skipped-only 显示 Partially completed | 后端汇总状态 PartiallyCompleted；前端未按 skipped-only 处理 | `historyDisplayStatus`；随后审计修复 failed 项不能弱化 | cleanupFormat 测试；`reload-06.png` |
| 10 | 真实清理中取消后结果卡片显示 Completed items 2；历史 Completed 2（1 完成+1 部分） | 前端把 partial 计入 completed；历史 summary 合并计数 | 结果卡片拆 completed/partial/cancelled 副说明；历史详情按 items 状态拆分 `historyItemBreakdown` | 先 RED 后 GREEN（cleanupFormat + PlanDialog 测试）；截图 `cancel-history-detail.png` |
| 11 | Rust 页 Clear selection 只清当前项目；Worktree 空选择重复底栏；窄屏路径逐字折行；History 行键盘入口不足 | UX 初期实现未考虑全局选择/窄窗口/可访问性 | 全局 clearSelection + 其他项目提醒；条件显示底栏；路径 truncate+title；时间 cell 改 button aria-label | 截图 `en-rust-latest.png`、`reload-05.png`、`reload-06.png`、`zh-dev-02.png` |
| 12 | 独立审计中危缺陷 1–5、低危 6/8/9/10/11 | 见 `independent-review.md` | 全部修复并回归 | core 42 tests、desktop 2205、cli 1636、frontend 967 全绿 |
| 13 | `tauri build --debug --bundles app` 退出 1 | 仓库 updater 公钥存在但本机未提供 TAURI_SIGNING_PRIVATE_KEY，在 `.app`/tar.gz 生成后的 updater 签名步骤报错 | 记录为已知限制；`.app` 本体已生成并运行验收；不修改仓库 updater 配置 | 最终候选构建同现象，见 `final-candidate.md` |
| 14 | 隔离 app 启动初期 AX 找不到 link | WebView 尚未完成首屏加载（自动化时序），稍后重试成功 | 等待加载后操作（验收脚本问题，非产品 bug） | N/A |
| 15 | src-tauri lock 首次更新发生 40+ 行无关传递升级 | walkdir 最低版本 `2.5.1` 高于 src-tauri lock 的 `2.5.0`，触发重新解析 | 约束放宽为 `"2.5"`，手工添加最小 lock 条目并用 `--locked --offline` 验证 | `dependency-and-license-audit.md` |
