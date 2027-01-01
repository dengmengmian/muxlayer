# R9 集成台账

- 基线 main：`4fba70c`（`git rev-parse HEAD`，`tree 41934e33a4e4cd4749dee4f2806d1573e44b56a0`）
- 开发分支：`cleanup-engine-r9`（基于 `4fba70c` 创建）
- 本轮 commit：
  - `d1eac42` `fix(cleanup-r9): support Cargo 1.98 split build-dir lock files`
  - `b18f0f5` `fix(cleanup-r9): group hardlinked duplicate objects and show aliases`
  - `b9aee01` `fix(cleanup-r9): protect git-tracked node_modules and tighten accounting`
  - `8ad907c` `fix(cleanup-r9): windows core compile baseline and hermetic test env`
  - docs commit：紧随其后
- 本地 main 集成：未执行
- push / tag / release：未执行
- 原因：R9.1～R9.8 与 R9 Final 大部分未完成；R9.0 Windows 真实能力未实现；不满足“公共核心门禁 + Windows 正式实现无占位/无 stub”的集成前置条件。

## 本轮提交组织（按逻辑拆分）

1. `fix(cleanup-r9): support Cargo 1.98 split build-dir locks`（R9-005）
2. `fix(cleanup-r9): hardlink duplicate grouping and alias reporting`（R9-016）
3. `fix(cleanup-r9): protect git-tracked node_modules and tighten accounting`（R9-022/R9-011/R9-013/R9-025）
4. `fix(cleanup-r9): windows core compile baseline and test isolation`（R9-001/R9-027）
5. `docs(cleanup-r9): record partial status, issue matrix and acceptance gates`
