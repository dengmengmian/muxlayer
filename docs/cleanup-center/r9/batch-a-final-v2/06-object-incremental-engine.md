# 对象级增量引擎

- 已落地对象级/依赖级：
  - Index：显式 ChangeSet（added/updated/removed/changed_directories/invalidated_subtrees/truncated），单链接/硬链接/目录移动/类型替换/权限/恢复/游标等 29 个单测场景与 1M/5M 崩溃矩阵；修复单链接重命名/移动误删（REV-01）。
  - Developer：`plan_incremental_projects` + `execute_incremental_projects` 依赖闭包；12 项目改 1 个 → affected=1/reanalyzed=1/reused=11，输出与 fresh full 逐字段一致（含 candidates）；受控总耗时 609ms。
  - Smart：`SmartRuleCache` + `smart_rules_for_path` 规则级复用；修复嵌套 temp/leftovers 路径映射（REV-02）；单缓存文件变化只重行相关规则。
  - Dupes：`ContentFingerprint`/`DupFingerprintCache` 持久化（dev/ino_hi/ino/size/mtime_ns/ctime_ms/algo 校验）与单文件变化局部分组更新；单文件变化只重读该对象（Stage4 仅在缓存命中组内跳过）。
- 未落地：Disk 目录节点级局部补丁、Large 文件对象级差量、Workspace/Repository/Asset 完整依赖模型；这些路径仍模块/快照级。
