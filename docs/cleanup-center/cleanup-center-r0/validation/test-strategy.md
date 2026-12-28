# 测试策略（Test Strategy）

> 遵循用户 TDD 规则（先写可失败测试 → 确认红因目标行为缺失 → 最小实现 → 跑绿全部 → 小步重构）。R0 不写产品测试代码；本章定义 R1+ 测试体系、命令与门禁。

## 1. 测试分层与工具

| 层 | 范围 | 工具/命令（R1 计划） | 隔离要求 |
| --- | --- | --- | --- |
| 核心单元测试 | `crates/muxlayer-cleanup` 内联 `#[cfg(test)]`：规则/路径/统计/判定/状态机 | `cargo test -p muxlayer-cleanup` | 纯内存/fake PlatformOps/GitRunner |
| 核心集成测试（文件系统） | `crates/muxlayer-cleanup/tests/*.rs`：临时目录真实 syscall | 同上 `--test fs_*` | `tempfile::TempDir`（mkdir 在 `/tmp`—确认非用户目录；断言 `starts_with(temp.path())`）；清理用 `TempDir` Drop |
| 核心集成（Git/Rust） | 临时 Git 仓库、临时 Cargo 工程（真实 `git`/`cargo build`；限制网络：std-only 项目） | `cargo test -p muxlayer-cleanup --test git_worktree --test cargo_target` | 所有 `git config user.email/name` 本地设置，`HOME` 不指向用户目录（`env("HOME", temp)` 仅测试进程）；不触碰真实仓库；cargo `CARGO_TARGET_DIR` 指向临时 |
| 适配层测试 | `src-tauri/src/cleanup/*` 的 DB/journal/plan/commands（`#[cfg(test)]` + 现有 `test_utils::{setup_temp_home, FS_LOCK, cleanup}` 与内存 SQLite） | `cargo test --manifest-path src-tauri/Cargo.toml cleanup` | 临时 HOME + 内存 DB（沿用现有范式）；不写真实 app_data_dir |
| 前端单元/组件 | `src/pages/cleanup/*.test.tsx`、`src/lib/cleanupApi.test.ts`（RTL + vitest + mock bindings/events） | `pnpm test:run`（含现有 `test:ui-css` 对比度门） | jsdom；mock `@tauri-apps/api` invoke/listen（现有测试范式） |
| UI E2E（可选 R2+） | 关键流程（扫描→结果→确认→结果、Worktree 阻止、卸载确认） | Playwright（仓库已有 `scripts/test-playwright-smoke.mjs` 模式；R2 再接真实 Tauri 驱动/客户端，R0 仅原型截图验证） | 独立临时 HOME/DB；测试用可丢弃应用/仓库 |
| 真实 macOS 验收 | 见 `validation/real-world-acceptance.md` | 手工 + 脚本化验收清单 | 专门测试机/可丢弃测试应用；不得卸载用户真实软件 |

## 2. 单元测试覆盖清单（规格 29.1）

- 项目识别：Cargo.toml workspace/nested/exclude；package.json；标记文件缺失/误判（如目录含 `.py` 但无 Python 项目标记 → 不识别）。
- 规则匹配：`MatchExpr` 各形式正/负例；排除条件；mtime 条件；证据→Tier→默认勾选映射；启发式永不默认。
- 路径处理：规范化、`..` 拒绝、相对路径拒绝、大小写变体、非 UTF-8（原始字节）、超长路径、symlink 组件。
- 文件分类：目录/普通/符号链接/fifo/socket/sparse（blocks=0）/硬链接（nlink>1）。
- 归属判断：L1/L2/L3/共享/Unknown 判定表（应用证据模型每行用例）。
- Git 状态判断：R0.1 三级证据表驱动（祖先关系=明确已集成；patch-id/squash/tree/merge-tree/diff-tree/cherry=疑似仅人工审查；unmerged/unknown/超时/命令失败阻止；每级正例+负例）；可移除决策函数全条件笛卡尔（定义 `product/git-worktree-cleanup.md` §3–4、`security/worktree-safety.md`）。
- Rust 目录识别：profile/triple/custom profile/自定义 target-dir & build-dir（`cargo metadata` 结果注入 fake）；`name-16hex` 正则；白名单；未知保留；四模式范围与保留期。
- 风险分类与默认选择：Tier 矩阵；条件降级（运行中/构建锁/时间/共享/Unknown）。
- 保护规则：每个内置保护正/负样本；用户保护覆盖；执行期重检。
- 目录重复统计：父子重叠、多规则命中、硬链接组内/组外、clone uncertain、sparse、symlink。
- 计划生成：TTL/代次/未知项拒绝/不可执行项拒绝（admin）/token 唯一。
- 状态变化：复核失败→Skipped；部分失败；取消；重复执行拒绝。
- 结果统计：freed 逐项累加（按实际删到的文件）；隔离不计 freed；volume_delta 对照；失败不计 freed。

## 3. 文件系统集成测试（规格 29.2，临时目录）

正常文件/空目录/大文件（1MB+）/大量小文件（1 万）/符号链接（指向目录外、指向文件、循环）/硬链接（组内、与选区外共享）/稀疏文件/重命名/替换 inode/文件消失/权限变化（chmod 000 子目录；注意测试进程可读性，用 `set_permissions` 恢复以便清理）/父子目录重复命中/执行中新增文件（并发线程创建新文件触发 ENOTEMPTY → PartiallyCompleted、新文件保留）/不可访问目录（不吞错）/恢复目标冲突（RestoreConflict）/任务取消（中途 cancel → 已完成不回滚、未开始 Cancelled）/崩溃恢复（手工把 DB state 置 `moving`/`running` 后调用对账函数断言）。

## 4. Git Worktree 真实测试（规格 29.3）

在独立临时仓库覆盖：主工作树、已合并（ff/merge commit/squash 多 commit/rebase/cherry-pick）、未合并、dirty、staged、untracked、ignored `.env`、locked、detached、prunable、submodule、nested repo、构建锁、计划后新增修改、活跃会话（fake）、外置卷路径（模拟 `/Volumes/...` 不存在）等全部表项（`security/worktree-safety.md` §6 WN1–WN18）。**任何本应受保护的 Worktree 被错误移除 = 严重失败（门禁阻断）。** 负控样本必须存在（不只是正例）。测试不得执行任何项目 hooks（断言标记文件不存在）。

## 5. Rust 真实测试（规格 29.4）

临时 Cargo 工程（std-only，离线可 `cargo build`）：普通项目、workspace（多 package）、debug/release/自定义 profile（`--profile ci`）、`CARGO_TARGET_DIR`、`.cargo/config.toml` target-dir、build-dir（Cargo 1.95 `build.build-dir`）、多 Worktree（两仓 clone 同 target 不同目录）、正在构建（build.rs sleep 4s 期间执行清理 → 断言 Blocked 且文件仍在）、手动文件（target/debug/notes.txt）/候选二进制（target/release/app）保留、增量缓存清理后 `cargo build` 成功重建、未知文件仍在、其他项目 target 不被删、错误路径不进计划。全部断言真实文件系统结果，不只单元 mock。

## 6. 应用卸载测试（规格 29.5）

使用独立测试 App Bundle（R3 在临时 HOME 构造 `.app` 目录 + Info.plist + 假容器目录/元数据 plist + 假 LaunchAgent plist；可另做真实可丢弃测试应用供人工验收）：普通、同名不同 Bundle ID、同开发商多应用（共享 group entitlement）、多版本、共享/独立容器、已移动、缺失（残留）、正在运行（fake running）、用户数据、应用缓存、偏好、名称相似无关联、不可访问目录、部分卸载失败（某文件 EPERM → PartiallyCompleted）。**本轮/测试不得卸载用户现有软件**。

## 7. UI 与端到端测试（规格 29.6）

设计用例：首页扫描→清理→结果→历史；取消扫描；扫描部分失败（权限）；选择项目清理；仅清 Rust 增量缓存；移除已合并 Worktree 保留分支；阻止受保护 Worktree 移除；普通/自定义应用卸载；残留扫描；恢复文件；恢复冲突；历史详情；权限未授权（Notice + 说明）；应用重启后恢复状态（历史/隔离持久、Running→RecoveryRequired、扫描结果需重新扫描）。R1 以 RTL 组件测试覆盖核心交互（状态机渲染、禁用/勾选逻辑、错误码文案映射）；真实桌面 E2E 在 R2+ 用可脚本化方式补（避免仅靠人工）。

## 8. 命令与门禁（R1 具体）

| 检查 | 命令 | 通过标准 |
| --- | --- | --- |
| 核心测试 | `cargo test -p muxlayer-cleanup` | 全部通过（含 ignored 的性能测试单独手动） |
| 桌面后端测试 | `cargo test --manifest-path src-tauri/Cargo.toml`（可选 `cleanup` 过滤） | 现有测试 + 新增清理测试全绿 |
| 前端测试/样式门 | `pnpm test:run`（vitest + `test-ui-css`） | 68+ 新测试全绿；对比度门通过 |
| 前端类型/lint | `pnpm build`（tsc）、`pnpm lint` | 0 error/warning（eslint max-warnings=0） |
| 依赖许可/安全 | `cargo deny check`（根 + `src-tauri --manifest-path`） | 通过（新增依赖在许可白名单） |
| 格式化 | `cargo fmt --check`、`prettier --check` | 通过 |
| 安全 grep 门 | 新增 CI/脚本 `rg -n "sudo|osascript|AuthorizationExecute|SMAppService|launchctl bootout" src-tauri/src/cleanup crates/muxlayer-cleanup` | 无匹配（白名单注释除外） |
| 负控门禁 | `validation/negative-controls.md` 全部用例 | 全部通过；任一失败阻断发布 |

## 9. TDD 执行顺序（R1 每个任务必须遵守）

1. 写最小失败测试（例：`AppNotRunning` 规则对运行中应用不默认勾选）。
2. 运行命令确认红，且失败原因是断言/缺失行为（非编译错误/环境错误）。
3. 写最小实现让测试变绿（不超范围/不加未要求功能）。
4. 跑全量相关测试（核心全部 + 前端受影响）变绿。
5. 小步重构（提取通用扫描/规则函数），每步复跑。
6. 修复 bug：先用能复现的最小测试锁住红，再修，保留测试。

## 10. 测试数据与环境约定

- **禁止生产代码 Mock**；测试/本地调试可用 fake 平台/内存 DB（测试专用模块）。
- 所有临时目录用 `tempfile` 或唯一前缀 `/tmp/muxlayer-cleanup-test-<pid>-<rand>`，结束清理；测试内断言路径位于临时根内，防止误指向真实用户目录。
- 测试不联网（除 R5 哈希/下载相关可选）；Cargo 测试项目零外部依赖（离线构建可能；R1 用 `--offline` 验证）。
- 不依赖真实用户 `~/.claude`、`~/.cargo`、`~/Library` 现状；需要 HOME 的测试用临时 HOME（`setup_temp_home` 范式）并串行（现有 `FS_LOCK`）。

## R0.1 测试策略修订（权威补充）

- **R0.1 原型真实浏览器验证**：Playwright Chromium（headless，file:// 真实原型）110 用例（`tests/run-tests.mjs` 54 + `run-tests-b.mjs` 56），覆盖导航/智能清理/开发清理/Rust/Worktree/应用/磁盘/大文件/重复文件/历史/隔离区/设置/负控/可访问性/响应式/深色/大数据/R1 模式；另有 RED 基线（修复前真实失败）、截图 49 张、对比图 3 组、大数据规模 100/500 项目、300 应用、100 Worktree。首轮失败与修复记录见 `../../cleanup-center-r0-1/issue-ledger.md`、`validation/interaction-results.md`。WebKit 本机二进制缺失，未验证，不将 Chromium 结果外推（见 `validation/browser-environment.md`）。
- **R1 正式测试（TDD）**：单元（项目识别/规则/路径/分类/归属/Git 状态/Rust 目录/风险/保护/统计/计划/状态/结果）；文件系统集成（symlink/hardlink/sparse/rename/replace/权限/父子重叠/执行中新增/取消/崩溃）；Git 真实仓库（三级证据：祖先=明确；patch-id/squash/tree/merge-tree=疑似不可移除；未合并/未知阻止；`.env`/密钥/用户保护/无法确认 ignored 永久阻止且无隔离绕过；主/锁定/Detached/注册异常/外置盘/子模块/目录变化/活跃/外部未知/构建中；批量/复核变化/重复点击）；Rust 真实工程（普通/workspace/自定义 target/build-dir/多 profile/共享 target/正在构建/未知/候选二进制/未知文件/全保护/空 + 持锁/TOCTOU/重建）；应用卸载（R3 测试 App Bundle，D9 默认保护/共享/官方流程/部分失败）；UI/E2E（R1 全部页面 + 负控 + 键盘 + 响应式 + 深色）；安全负控保留为永久测试；阶段门禁见 `roadmap/phase-gates.md`。
- R0 原「6 级集成表」用例改为三级证据表（见 `product/git-worktree-cleanup.md` §3）；R0 原「智能清理 `$TMPDIR`/日志」用例移至 R4 并采用保守条件。
