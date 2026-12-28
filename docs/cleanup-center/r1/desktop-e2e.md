# 正式 Tauri Desktop 端到端验收

- 应用：debug 打包 `MuxLayer.app`（隔离数据目录 ID `com.mengmian.agentgate.cleanup-r1-lab`，数据目录 `~/Library/Application Support/com.mengmian.agentgate.cleanup-r1-lab/agentgate.db`，不触碰正式安装/用户配置）。
- 驱动方式：本机屏幕处于 loginwindow 锁定会话，cmux-cua daemon 不可用；使用本轮自写 Swift Accessibility 工具（`axdo` 仅 AXPress/设值/按键）驱动真实 Tauri WKWebView，并使用 `screencapture -x -o -l <windowid>` 抓取真实窗口。原生 NSOpenPanel 能打开，但锁屏下键盘文件导航困难，故取消后改用产品内“Enter path manually”正式入口（原生选择器另见 E2E-02 备注）。
- 截图全部为真实 MuxLayer 窗口像素（2560×1600 物理像素，窗口逻辑 1280×800 等），位于 `evidence/screenshots/`。

| ID | 场景与操作 | 结果 | 关键证据 |
|---|---|---|---|
| E2E-01 | 首次进入清理中心 | PASS：无示例数据/虚构容量/未实现入口；未扫描显示引导 Rescan；开发根初始为空时有添加目录引导 | `01-first-entry.png`、`reload-03.png` |
| E2E-02 | 添加开发根目录（正式入口输入 `/tmp/.../root`；设置页持久化） | PASS（手动路径入口；原生 NSOpenPanel 打开/取消已验证，未在锁屏下完成原生 picker 文件选择；多根目录在最终主线冒烟中补充验证） | `16-cleanup-settings.png`、`reload-12.png` |
| E2E-03 | 多项目扫描：进度、取消、完成、结果 | PASS：真实发现 12/13 个项目（后续新增 slow 为 13），统计与真实目录一致；取消显示 Cancelled 状态与提示 | `02-scanning.png`、`reload-04.png`、`34-scan-cancelled.png` |
| E2E-04 | 排序（total/build/cleanable/name/recent）、搜索、筛选（类型/状态/仅可清理/仅受保护/清空）、详情、返回 | PASS | `07-sorted-by-cleanable.png`、`15-sorted-build.png`、`06-project-detail.png`、`en-project-detail-latest.png`、`zh-dev-02.png` |
| E2E-05 | 单项目 Rust 清理：alpha 选择→计划→确认→结果→重建/测试/运行 | PASS：384 KB 真实 freed；源码/二进制保留；重建测试运行通过 | `08-rust-page.png`、`09-rust-selected.png`、`10-plan-dialog.png`、`11-executing.png`、`12-result.png` |
| E2E-06 | 多项目批量清理（alpha/custom/ws/git-demo/wt-feature 共 5 items）+ 受保护/构建中跳过 | PASS：计划 5 items 896 KB；gamma/shared1/shared2 Protected 不入选；custom 构建中场景被 skip；结果与历史一致 | `20-batch-selected.png`、`21-batch-plan.png`、`22-batch-result.png`、`19-after-protection-rescan.png` |
| E2E-07 | Worktree：3 worktrees 按仓库分组、状态、详情、仅清理 `wt-feature` 构建缓存 | PASS：84 KB 清理；Git 分支/历史/未跟踪/修改/.env 不变；刷新后工作树可用 | `24-worktrees-grouped.png`、`25-worktree-detail.png`、`26-worktree-plan.png`、`27-worktree-result.png` |
| E2E-08 | 生成计划后启动真实 Cargo 构建，再从正式界面确认 | PASS（负控预期成功）：后端检测构建锁，2 items Skipped（Target is building — skipped），0 B 删除 | `22b-build-in-progress-plan.png`、`23-build-conflict-result.png` |
| E2E-09 | 扫描取消、清理前取消、清理中取消、受保护跳过、权限不足 | PASS：扫描取消（`34-scan-cancelled.png`）；对话框关闭取消未执行；真实清理中取消（`cancel-result.png`：1 completed 28 KB + 1 partial 8.29 MB，不恢复提示；真实 30,004 文件白名单 session 计时）；受保护跳过；`locked-dir` 权限不足扫描标记 incomplete（`33-permission-incomplete.png`）。执行阶段权限不足/部分失败由核心负控覆盖，未构造真实 Desktop 执行期 chmod 失败弹窗 | `cancel-result.png`、`cancel-history-detail.png`、`reload-07.png` |
| E2E-10 | 重启后配置/历史/打断恢复/不自动续跑 | PASS：重启后 dev roots、排除、保护、设置持久化；Running 历史恢复为 Interrupted；无自动重放；历史列表 6 行含 Cancelled/Skipped-only/Interrupted | `28-restart-cleanup.png`、`29-restart-settings.png`、`30-history.png`、`31-history-detail.png`、`reload-06.png`、`reload-07.png` |
| E2E-11 | WKWebView 渲染与交互：字体/图标/列表/checkbox/导航/详情抽屉/对话框/长路径/深色/缩放/中文/英文 | PASS（见 `desktop-visual-review.md`；键盘全量 Tab 遍历未自动化，仅 AX 可访问按钮/标签与焦点可用性抽查） | 多张截图 + `zh-dev-01/02.png`、`37/38-dark-*.png`、`39-43-narrow/min/large-*.png` |

## 注意/限制

- 桌面验收主要在 debug `.app` 上完成；`pnpm tauri build --debug --bundles app` 在生成 `.app` 与 `.app.tar.gz` 后因本机未提供 updater 私钥而在 updater 签名步骤返回非零，**未验证签名/发布 updater 分发**；app 本体可正常启动运行。最终候选在 main 上重新构建并冒烟（见 `final-candidate.md`）。
- 原生 NSOpenPanel 在锁屏会话中通过 AX 打开过（`02-native-picker` 记录），未完成文件选择；手动路径输入是正式产品入口，走同一 `cleanup_dev_roots_set` 命令。
- 屏幕录制权限/锁屏环境限制导致无法做真实键盘一律遍历与手动滚轮滚动；页面内滚动通过可滚动区域与截图观察。
