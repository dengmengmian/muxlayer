# 真实验收方案（R0.1 权威）

> R0.1 已完成的真实验收：① **静态原型真实浏览器验收**（Chromium headless，110 用例，见 `../../cleanup-center-r0-1/validation/`）；② **隔离临时目录技术验证**沿用 R0 V1–V6（历史）。正式产品验收在 R1 实施后进行，以下为 R1 验收规范。

## 1. R1 真实环境验收原则

- 只在**独立临时目录/临时 HOME** 内构造真实项目、真实 Git 仓库与真实 Rust 构建；所有对象可证明由测试创建；**禁止触碰真实用户项目/缓存/磁盘/软件**；不请求 sudo/FDA/root；不联网。
- 记录：OS/架构/rustc/cargo/git 版本、命令、期望、实际结果、证据（脱敏日志摘要/截图/`df` 前后/哈希）、失败项；使用普通用户权限。
- 测试根 override 仅 debug/显式环境变量（`MUXLAYER_CLEANUP_TEST_HOME` / dev_roots 设置），生产构建不读取；不暴露隐藏后门。

## 2. R1 真实 Cargo 验收（必须全过）

构造真实小工程（离线可构建、少依赖）：
1. 普通项目（debug/release/自定义 profile `ci`）：`cargo build` → 探针/扫描识别 → 计划仅含经校验 incremental → 清理 → 记录释放 → **`cargo build` 重新成功**；在 target 中手动放置 `notes.md`/候选二进制 → 清理后仍存在；再执行一次计划应无可清理项或跳过。
2. Cargo Workspace（2–3 成员）：workspace 根去重、共享 workspace target 合并统计；构建→清理→重建。
3. 自定义 target（`.cargo/config.toml` `build.target-dir = ".cargo-targets/x"`）：发现/统计/增量清理→重建；原默认 `target/` 不误判。
4. 自定义 build-dir（`build.build-dir = "build"`，工具链支持时；不支持则记录 `Unknown` 保守）：`cargo metadata.build_directory` 识别/统计；断言 target 与 build 分离展示。
5. 共享 target（两临时项目配置同一 target）：独立展示且默认保护、不可选、不清理。
6. 多 Worktree：同一临时仓库 main + 2 linked worktree（含干净已合并/未合并/`.env`/仅内容等价疑似已集成/脏/锁定/Detached）：R1 只读列表字段与证据分级正确；`.env` Worktree 无移除按钮/无隔离入口；构建产物清理只影响选中 worktree，本体/源码/分支/`.env` 不变。
7. 正在编译：后台真实 `cargo build` 运行中 → 计划禁用/执行复核 Skip/Blocked；**并发持锁测试**：执行删除期间尝试 `cargo build` 应等待锁释放；清理后重建成功。
8. 构建状态未知：临时构造/选择 `.cargo-lock` 缺失或不可读 → 保守阻止、无可选 checkbox、计划禁用。
9. 增量内未知文件/符号链接：构造未知文件与 symlink → 该单元保留并报告；清理不删除未知文件。
10. 全部受保护/无可清理内容：UI 空/受保护状态正确、无计划入口。
11. 权限拒绝：在临时目录对子项 chmod 000（测后恢复）→ 扫描 `permission_denied`、不中断、不计 0 占用、不误删。
12. 取消/部分失败：扫描取消 100ms 内无副作用；执行前模拟状态变化（目录重命名/替换）→ `Skipped`；部分失败保留未完成项；结果/历史/列表一致。
13. 历史/设置重启保持：重启桌面（dev 或构建后运行）→ 历史、保护规则、开发根、保留期保持；进行中任务标记中断而非成功。

## 3. R0.1 原型真实浏览器验收（已完成，证据）

- Chromium（Playwright 1.61.0，headless）file:// 加载最终原型：110 用例（54 + 56），49 张实机截图（1440×900 主尺寸、1024×768 窄窗口、深色、R1 模式），3 组 before/after 对比，100/500 项目、300 应用、100 Worktree 大数据。
- 首轮真实失败：R0 原型 RED（Rust 自定义零选择生成 9 项计划；`.env` 隔离绕过）；R0.1 重写过程中与首轮测试发现并修复：应用执行提交 `s is not defined` 崩溃、结果页 hash 未同步、结果「查看历史」丢失选中、磁盘基础页选择被清、wt-build 扣减用错字段、开发子 tab 缺失、应用清除筛选按钮缺失、表头半选态缺失、inode 术语暴露、窄窗口详情遮挡导航等（见 `../../cleanup-center-r0-1/issue-ledger.md`）。
- 未完成：WebKit/WKWebView 实机未验证（本机无 Playwright WebKit 二进制）；R1 正式 Tauri 产品 E2E 在实施后执行。

## 4. R2+ 真实验收（概要）

- R2：Worktree 移除真实 Git 负控（全部阻止场景；移除后分支保留；`.env` 保护；hooks 不执行；复核变化跳过）；Rust 精细清理须在临时项目验证重建正确性/增量成本/收益后逐项开放；Node/Go/Python 各临时项目验收；Agent 数据保护负控。
- R3：可丢弃测试 App Bundle（授权后安装/卸载）；普通/深度/自定义/批量/残留/共享容器/官方流程/部分失败；不卸载用户现有软件。
- R4：智能清理保守规则与日志/临时文件归属负控（未确认归属不默认、不递归整目录）；隔离区恢复/冲突/清空/历史；权限不足。
- R5：磁盘分析下钻/口径/不可访问/大文件/重复文件（每组保留一份/硬链接不算重复/APFS 不确定）；清理入口不直接删。
- R6：启动项只读与系统机制真实 macOS 验证（未验证假设清单见 `product/startup-management.md`）。
- Final：完整功能回归、真实 macOS 环境、安全负控、性能、UI、打包分发、其他模块（模型网关/Agent 网关/网络中心/MeshVia）交叉回归、主线集成、遗留清理。
