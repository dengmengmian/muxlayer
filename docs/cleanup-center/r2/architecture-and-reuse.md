# 架构与复用

## 统一链路

`Scan → Discover → Attribute → Classify → Protect → Select → Plan → Confirm → Revalidate → Execute → Verify → Record`

- 继续使用 R1 的 `muxlayer-cleanup` 数据模型、ProtectionPolicy、Plan/PlanStore、Executor、SQLite history、Tauri manager/store 和 React/i18n 页面。
- 新增的是按对象类型的检测器/执行策略，而不是第二套计划、第二套历史或前端删除规则。
- 新增核心模块：
  - `tree.rs`：通用目录树快照与 fd-relative 安全删除、live hardlink 记账。
  - `ecosystem.rs`：Node/Python/Electron/Swift/全局缓存的归属识别、受控环境探测、命令白名单与路径校验。
  - `worktree_remove.rs`：Worktree 移除/失效注册清理的复核与执行。
- 修改核心模块：`rustmod.rs`（Cargo 能力矩阵、Profile bundle、工具链固定）、`plan.rs`/`execute.rs`（统一 Rust/资产/Worktree/Prune 计划与逐项事件）、`scan.rs`、`worktree.rs`、`types.rs`、`proc.rs`、`fs_safety.rs`。
- 计划语义：Worktree 移除（高风险）与普通缓存清理禁止混合生成，必须分开确认；父子/跨类别重复目标归并或阻止；资产命令只接受白名单动作，返回路径不能由前端指定。
