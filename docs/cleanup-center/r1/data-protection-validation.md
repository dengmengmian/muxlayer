# 数据保护策略验证

## 内置不可关闭保护（7 组，见设置页只读列表）

1. 系统关键路径：`/System`、`/usr`（除 `/usr/local`）、`/Library`、`/private/etc`、`/bin`、`/sbin`、`/dev`；
2. 环境变量/密钥/凭据：`.env*`、`*.pem`、`*.key`、`*.p12`、`*.p8`、`*.jks`、`*.keystore`、`*.mobileprovision`、`**/id_rsa*`、`**/id_ed25519*`、`**/credentials*`；
3. `.ssh`、`.gnupg`；
4. `.git` 管理目录；
5. Agent 数据/指令：`.claude`、`.codex`、`.cursor`、`.muxlayer`、`MindSpace`、`CLAUDE.md`、`AGENTS.md`；
6. MuxLayer 自身应用数据与运行目录；
7. 规则优先级最高，内置保护不可关闭；用户 path/pattern/exclude 仅叠加。

## 用户规则

- `path`：规范化+canonicalize 辅助，组件级前缀（大小写不敏感；`/a/b` 不匹配 `/a/bevil`），覆盖后代；
- `pattern`：glob `* ? **`，无 `/` 匹配任意组件，含 `/` 多段或锚定 `/` 前缀匹配路径及其后代（本轮修复了非锚定多段如 `**/target` 不覆盖后代的中危缺陷，补回归测试 `non_anchored_pattern_with_multiple_segments_protects_descendants`）；
- `exclude`：仅排除扫描/清理范围，不替代保护；移除 root 仅移除配置，不删除目录；
- 保护/排除检查在所有入口复用：扫描 candidate 生成、计划创建、执行前复核；计划生成后新增/修改保护规则会触发 `PROTECTED` 跳过（`tests/plan_execute_test.rs` 负控 + 独立审计修复 manager 锁内加载策略与 mutation 序列化）。
- 用户目录规则（lab）：`gamma` 设置为永久保护后，其 Rust 页面 rows 全部 Protected、0 可清理，计划阶段被跳过；`_bulk` 作为 exclude 不参与扫描。

## 保护对象清单

已由测试/真实 UI 覆盖：源码（只读扫描）、用户配置/文档（不在 target 内或受保护不进入候选）、`.env`/`*.pem`/SSH Key 示例（worktree ignoredProtected + protection_test）、Git 管理文件、最终二进制（root binaries/binary row 永不成为候选）、独立候选二进制、未知文件/未知目录（Protected/Unknown，仅统计）、正在运行/构建中（Cargo 锁）、共享构建目录、MuxLayer 自身数据/运行目录、授权范围外目录、正在使用的构建目录、非 UTF-8 路径、符号链接。

## 审计发现与修复

- 独立审计发现 manager `protections_add/remove` 不参与执行互斥、policy 在 state 锁外加载：已修复（`begin_execute` 在 state 锁内加载 settings/rules 并构造 policy；保护规则 mutation 持锁并拒绝执行中修改；`dev_roots_set` 持锁完成校验/保存/标记 stale）。
- 审计发现 root 输入先检查 FORBIDDEN 再 canonicalize 可被符号链接绕过：已修复为先 canonicalize 并对原始与 canonical 路径双重 FORBIDDEN 检查。
- 审计发现非锚定多段 pattern 不覆盖后代：已修复并补测试。
