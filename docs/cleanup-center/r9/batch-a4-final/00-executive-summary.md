# A4 Final Closure 执行摘要

## 结论：PARTIAL（有实质进展，不可宣称全部完成）
在分支 `cleanup-r9-a4`（从实际 A4 HEAD `7440a69` 创建；提示词中的 `cleanup-r9-a4`/`0d4bc71` 已被合入 main）完成两笔生产/测试提交：
1. `613b5c4`：Cargo 夹具环境隔离（修复 `rust_profile_test` 5/5 sccache 失败）；轻量应用发现不再在扫描路径启动 codesign/mdls/读取证据树；新增应用证据状态、按需富化、关联 group claims 按需解析；统一结构化外部进程 trace（隐私安全字段 + 上下文传播）。
2. `3583e39`：Large 文件对象级增量（按索引路径查询单对象 + 与 fresh full 逐对象对账通过）；Cargo metadata / git ls-files / cargo version 缓存；Smart/Large/Dupes 旧入口计划统一走 `globalPlanCreate`；全局页降级为可选并保留共享选择；AppsPage 可见行富化；新增 bindings。

## 真实结果要点（Release，Round 1；3 轮统计见 24-final-performance.md）
- 子进程：开发 94（v2 110）、HOME 114（v2 206）、内部盘 115（v2 137）；扫描路径无 codesign/mdls/应用预热阻塞。
- 真实扫描：开发 17.46s（v2 18.57，>15 FAIL）；HOME 56.91s/索引 41.11s（v2 62.86/44.28，>45/35 FAIL）；内部盘 87.63s/索引 67.93s（v2 91.16/69.11，>60/45 FAIL）。
- 内存：峰值 dev 327MiB、HOME 748MiB、内部盘 1145MiB，仍超目标；未做 heap profile。
- 增量：controlled 单普通文件 154ms、单项目 482ms、单大文件 159ms；Large 对象级增量在专用集成测试中 `objects_updated=3/objects_reused>=1/full_rescan_count=0` 且与全新 full 扫描一致；真实自然复扫 HOME 8.05s / 内部盘 24.6s（仍 >5s）。
- 测试：cleanup 267 passed；index 80 passed；Tauri lib 2308 passed/5 ignored；cleanup 集成 39 passed；全量 vitest 83 files/1148 passed + tsc PASS；python coverage 3 passed；Windows cleanup cross-check PASS。
- 未完成：Disk 全树退役/懒加载、真实业务空间数字、B01–B12、heap、三次对账/Top100、真实 Desktop（锁屏）、Windows 原生/索引编译（缺 MSVC SDK）、30 分钟长稳、独立复审、C01–C10/P21–P30 全矩阵、跨模块共享选择 UI。

## 客观状态
CORE_ENGINE_CLOSURE=PARTIAL；MACOS_BACKEND_CLOSURE=PARTIAL；MACOS_DESKTOP_CLOSURE=BLOCKED；WINDOWS_IMPLEMENTATION_CLOSURE=PARTIAL；WINDOWS_NATIVE_QUALIFICATION=BLOCKED；CROSS_PLATFORM_RELEASE_READINESS=NOT_READY；BATCH_A_FINAL_OVERALL=PARTIAL；READY_FOR_BATCH_B=NO。
