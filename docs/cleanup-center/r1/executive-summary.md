# Executive Summary

Cleanup Center R1 已在 MuxLayer 正式产品中实现并通过真实 macOS Tauri Desktop 验收：多开发根目录 → 扫描 → 排序/筛选/多选 → 项目与 Worktree 分析 → 后端生成清理计划 → 复核执行 → 真实结果 → SQLite 历史 → 重启恢复。

- 清理能力**仅**限通过 T2 结构校验的 Cargo 1.95.x incremental session 目录；不整删 target、不触达源码/密钥/最终二进制/未知文件；共享构建目录、构建中（flock 持锁）、构建锁未知、授权范围外一律只读或跳过。
- 真实清理在独立临时项目（`/tmp/muxlayer-cleanup-center-r1-lab/root/`）验证：`alpha` 单项目 2 units 384 KB → 重建 + `cargo test` + 运行二进制；`custom`（自定义 target/build-dir 双锁）与 `ws`（Workspace 两成员）等批量 5 items 896 KB；Worktree `wt-feature` 清理 84 KB 后 Git 历史/分支/未跟踪文件/.env 完好。
- 本次真实验收发现并修复的问题见 `issue-ledger.md`（例如 Cargo 1.95 把 incremental `.o`/`.rmeta` 硬链接进 deps 导致释放量口径修正、英文界面泄漏中文后端原因、取消结果计数/历史计数区分部分完成）。
- 工程门禁：核心 crate 41 测试、src-tauri desktop lib 2205 测试、CLI lib 1636 测试、前端 967 测试、clippy/fmt/tsc/eslint/prettier/品牌/版本/构建全绿；`cargo deny` 结果与基线一致（仅新增 1 条既有 wildcard 策略计数，无新增漏洞/许可证问题）。
- 最终候选与 main 集成：见 `final-candidate.md` / `main-integration.md`；本机正式安装、系统权限、网络设置均未修改；未 push、未建 PR/Tag/Release。
