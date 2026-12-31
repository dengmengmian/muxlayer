# R9 执行摘要

本轮只完成了 R9.0 的一部分，未完成 R9.0 全部验证，也未进入 R9.1～R9.8 主体开发。完成的可验证工作：

1. 恢复 cleanup crate 自动化测试基线：213 passed / 0 failed；修复测试对用户 sccache/incremental 配置、Cargo 版本与 pnpm 环境的隐式依赖。
2. 修复 R9-005：Cargo 1.98 split build-dir 锁文件（`.cargo-build-lock`、`.cargo-lock`、`.cargo-artifact-lock`）识别与探测，cleanup/rebuild 回归通过。
3. 修复 R9-016：重复文件硬链接内容副本参与分组，按 inode 只计一个对象，暴露硬链接别名，保守计算可释放量。
4. 修复 R9-022：Git 跟踪的 node_modules 不再可清理；Git 状态检查失败时保守保护。
5. 局部修复 R9-011 / R9-013 / R9-025：cleanable=false 归零 reclaimable；构建目录分类需生态证据；protected_bytes 仅扣减构建域可清理量。
6. 修复 R9-001 Windows 目标编译错误（15 → 0），但 Windows 真实身份/计量/执行/隔离仍未实现。
7. 前端增加硬链接别名提示；tsc 与相关前端测试通过。

未完成：R9-002/003/004/006～010/012/014/015/017～021/023/024/026/029/030 及 R9 Final 全部门禁。未合并本地 main、未 push/tag/release。
