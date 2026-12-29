# 最终候选、本地 main 与集成状态

## 1. 提交序列（分支 `feature/cleanup-center-r7`，均本地未 push）

| Commit | 内容 |
|---|---|
| `f1eb335` | 核心：Scope、共享快照、磁盘/大文件/重复文件、安全一致性 |
| `abd1f3c` | Tauri：scope API、disk/large/dupes job、图标内存、DB 状态、bindings.ts |
| `568022d` | Frontend：统一 Scope UX、默认整个 Mac、i18n、图标缓存、100MB 默认 |
| `ac8d1fa` | 验收工具：tracked scripts + R7 场景 + 断言/焦点修复 |
| `8b175e0` | 文档基线/范围/架构/用户说明 |
| `30c06bf` | 独立审计修复（覆盖率保真、refresh/增量、scope 清洗、脚本收紧） |
| 后续文档提交 | 本 docs/evidence 补齐（纯文档，产品源码与构建输入不变；需以 `git diff 30c06bf..HEAD -- crates src src-tauri scripts` 为空验证） |

## 2. 最终产品候选

- Commit：`30c06bff0062907203033c70f0bab62cdf3cd7b8`
- Tree：`8d2f098aaa3d1ed19081f0e29c620c5234d8ed1d`
- Debug SHA-256：`4954fb2af9c5be7ce3bd8c50fdfd32221a24354172a411864d122d9ba620c948`
- Release SHA-256：`8a89cd2ff21d9caa64c286bd44c4e4dc001010f3d48ae2d2444ef6800e1f7c75`
- 构建时间：2026-12-30 00:56–00:59（UTC+8 本地），两构建 exit 0。
- 验收证据身份：
  - 最终候选：工程/自动化测试（root 1437、Tauri 2215+4、frontend 1104）与构建 SHA 对应 `30c06bf`；
  - GUI 验收证据来自 pre-final dirty 工作树（binary SHA `2568bebe…`/`9a6c1efb…`/`c456521d…`/旧 Release），**不是**最终候选 binary；原因是锁屏阻塞；
  - 因此 `FINAL_CANDIDATE_IDENTITY` 为 PARTIAL：源码与二进制身份一致，但最终候选 GUI 验收证据缺失，未拼接不同候选伪造 PASS。

## 3. 本地 main 集成状态

| 项 | 值 |
|---|---|
| 初始 main | `ffe70993f081923cd1ad34f96ee2c57a42a58c75` |
| 合入前 main HEAD | 未变化（合入前检查时仍 `ffe70993…`，工作区 clean） |
| 合入方式 | **未合入** |
| 原因 | 21.1 合入条件未全部满足：最终候选 Debug/Release GUI 验收被锁屏阻塞；Release 完整验收未执行；R2.3 36 场景/R3–R6 全矩阵未完整重放；部分故障注入/负控未完成 |
| 强制/部分合入 | 未执行；未修改 main、未丢弃任何其他任务提交 |
| Post-integration verification | NOT_RUN |
| 分支/worktree | 保留 `feature/cleanup-center-r7` 与 `/Users/mengmian/Develop/app/dengmengmian/MuxLayer-cleanup-r7`，等待解锁后完成验收并合入 |

## 4. 解锁后的继续步骤（可复现）

1. 用户解锁 macOS；`source scripts/cleanup-acceptance/r7env.sh`，按 16/12 文档分别对最终候选 Debug/Release 重跑 `s_r7_scope.py`、`s_r7_memory.py`、`s_r7_perf.py`（Release 30k，可选 150k）、`s_r7_real.py`。
2. 运行/适配 R2.3 36 与 R3–R6 全矩阵、R6 焦点、完整负控/故障注入、视觉矩阵与英文/深色截图。
3. 若全部门禁通过：从最新 main 重新集成/构建统一候选 → 全量验收 → `git merge --ff-only`（或带合并 commit 的安全推进）→ 合入后复验 → 清理分支/worktree/临时资源 → 输出 READY/CLOSED。
4. 若仍有失败：继续修复并重跑，不以建议替代。
