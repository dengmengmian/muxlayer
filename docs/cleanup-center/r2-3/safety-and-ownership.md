# 安全、归属与负控

## 历史遗留复核

- R1–R2.2 的全部 FAIL/PARTIAL 项已汇入本地 `docs/dev/cleanup-center-r2-3/evidence/baseline/` 与 issue ledger；R2.2 遗留中性能/内存中风险（CGU `fs::read` 全量读+`windows().any()`）本轮已修复。
- 历史未关闭的 18 场景补全、真实目录重扫、峰值 RSS、完整 A/B、跨模块回归见其他文档；仍保留的流程缺口如实标注。

## 构建单元归属（rust_build_artifacts）

允许删除的文件必须同时满足证据链，绝不依赖单一后缀/目录名/时间戳/哈希：
1. `.fingerprint/<pkg>-<16hex>`：marker+JSON 配对、目标名、JSON 内容校验；哈希与 deps 产物交叉匹配。
2. deps 产物：内容格式校验（Mach-O/ELF exec、ar archive rlib/a、`rust` rmeta、Mach-O dylib、`.d` dep-info、`.rcgu.o` 对象头+CGU 文件名标识+项目工作区路径）。
3. dSYM：plist/DWARF MH_DSYM filetype 10/Relocations yml 结构+内容校验。
4. build/<pkg>-<hash>：仅允许已知 Cargo 顶层布局（out/**、output、root-output、stderr、invoked.timestamp、build-script-build、build-script-build-<hash>[.d]），相对符号链接词法不越界。
5. 未归属/未知/保护条目计为 residual；整组 Profile 仅当 residual 全为 0 且 general blockers 为空且 units 非空才可整体清理；否则只生成单元级候选且只删除验证通过的单元文件。
- 负控覆盖：伪造 hash 的 rlib/exe/rmeta、损坏 fingerprint JSON、外部硬链接、build 顶层 unknown、hidden/.env、escape symlink、handmade 工具、user-note 等均逐字节保留；`r23_ownership_test`、`r22_unit_cleanup_test`、`r23_hardening_test` 及桌面 rust-units-mixed E2E 实测（删除 218 文件、0 新增/修改，4 个关键未知/保护文件哈希与外部 symlink 目标不变）通过。
- 多版本工具链固定（1.90/1.94/1.95/1.98）、未安装 pin 只读、祖先 pin、pin 冲突（同目录两个 pin 文件）保守阻止，核心与桌面 rust-missing-pin/rust-pin-conflict 验证。

## 文件系统/计划完整性/执行

- 核心保持 `#![forbid(unsafe_code)]`；fd 相对 `openat(O_NOFOLLOW)`/`unlinkat`/`rmdir` 前后 dev/ino/路径身份复核，快照预复核取消感知。
- 计划 create/revalidate 只缩不放；TTL；确认串；Rust 构建锁 `.cargo-lock` 与 split build-dir 目标锁 flock 占用检测（E2E-28 实测并发 cargo build 时 3 项全部 BUILD_IN_PROGRESS、0 删除、构建继续成功）；front-end 选择不构成授权。
- 目标生成计划后删除：E2E-17 实测 refresh-node node_modules 在计划后移除 → Skipped/DIR_CHANGED，“已跳过（未执行任何删除）”，其余文件保持。
- 取消/部分完成：node-slow 在已删除 12389/50000 文件时取消 → 48.4 MB 计入、37611 剩余、残留计数与历史 files_deleted 一致、2.2s 后不自动续跑；mega 855 项取消 → 445 completed + 1 partial + 409 cancelled，历史与 UI 一致。
- 崩溃：对 node-slow 删除中 SIGKILL；DB 保留 Running intent；重启后 RecoveryRequired/Interrupted，“不会自动继续”，磁盘计数保持 28167。最终二进制重复崩溃恢复验证通过。

## Worktree 安全

- 主工作树永不可清理；submodule 拒绝自动移除；dirty/untracked/unknown ignored/.env 等永久/保守阻止；regenerable ignored 必须 scan-time verified roots 与 live 重算交集，不能扩大；`worktree_build_state` 对锁缺失/Unknown 保守阻止；使用官方 `git worktree remove` 不带 `--force`，永不 `git branch -d/-D`；移除后复核目录/注册/其他 worktree/分支 HEAD。
- E2E-08 实测 demo-regen-root（集成 + verified regenerable ignored target）移除成功，分支保留在原 commit，其他 worktree 与 main 不变。
- E2E-10 / E2E-29 最终二进制：2 个 worktree 批量移除，干净项 completed/保留分支；chmod-500 父目录项真实 `git worktree remove` Permission denied → **Failed / GIT_REMOVE_FAILED**（不再误归类 Skipped/PROTECTED），0 skipped，分支 feature-final-ok/fail 均保留，失败目录空壳保留并提示可能部分修改、需重新扫描。
- 已知低风险边界：revalidate 与 git remove 之间极小 TOCTOU 窗口（git 自身二次拒绝）；cherry-pick 失败归类保守为 Unmerged 而非 Unknown；未尝试强制清锁。

## 扫描零副作用

- 固定工具链、禁 rustup 自动安装/联网（RUSTUP_AUTO_INSTALL=0，GOTOOLCHAIN=local），Git `GIT_CONFIG_GLOBAL=/dev/null`、`GIT_CONFIG_NOSYSTEM=1`、`GIT_ATTR_NOSYSTEM=1`、hooks/fsmonitor/untrackedCache 禁用，repo-local filter drivers 枚举并覆盖；cwd 隔离；子进程进程组预 exec 设置、timeout/cancel 杀组回收孙进程；全局缓存白名单形状校验（Go README、pip 名称+http-v2/wheels、pnpm 路径组件；拒绝根/HOME/祖先/叶子 symlink）。
- 真实目录只读重扫后 `~/.rustup/toolchains` 仍为 1.90.0/1.94.0/1.95.0/1.98.0 且 stable→1.95.0，`~/.rustup/settings.toml` SHA-256 `6e498e53…c87ea` 与 mtime 未变；真实目录的读取/扫描未产生项目写入证据。
