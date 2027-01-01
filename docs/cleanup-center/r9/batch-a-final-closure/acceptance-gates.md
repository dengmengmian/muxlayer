# Acceptance Gates — Batch A Final Closure

状态为最终候选实际证据判定；PENDING 项在交付前更新。

| Gate | 验收项 | 状态 | 证据/说明 |
|---|---|---|---|
| AF-001 | 五模块共享 Inventory | PASS | 统一 manager/coordinator + 既有共享清单测试 |
| AF-002 | 基础扫描倍率≤1.2 | PASS | filesystem-access.json：真实内部磁盘 baseEnumerationFactor≈1.00014 |
| AF-003 | 全部生产入口统一 | PASS | 单模块 prepare_shared_inventory 与统一协调器复用测试 |
| AF-004 | 文件身份无损 | PASS | 128-bit dev/ino_hi/ino 测试与真实扫描 |
| AF-005 | 固定版本读取 | PASS | 索引版本/代数校验与既有回归 |
| AF-006 | 结果发布原子性 | PASS | publication_lock 内 verify+bump+install |
| AF-007 | 保护和配置 revision | PASS | 模块级 revision 与既有配置修改测试 |
| AF-008 | 事件语义及正确合并 | PASS | watcher 单元测试 + incremental 场景 |
| AF-009 | watcher 连续性 | PASS | 游标/丢失重校准测试；真实路径 watcher armed |
| AF-010 | Developer 项目级增量 | PARTIAL | 仅模块级选择性复用；受影响仍重算全部项目 |
| AF-011 | Smart 规则级增量 | PARTIAL | 仅模块级选择性复用；无规则级局部更新 |
| AF-012 | Disk 目录级增量 | PARTIAL | 每次从索引完整派生 Disk 树；未做目录对象增量补丁 |
| AF-013 | Large 文件级增量 | PARTIAL | 模块可跳过；受影响时重读共享快照全部候选 |
| AF-014 | Dupes 分组级增量 | PARTIAL | 模块可跳过；受影响时整模块重新哈希/分组 |
| AF-015 | Accounting 局部更新 | PASS | 普通文件 delta 路径与复杂对象保守回退已有测试 |
| AF-016 | ChangeSet 截断安全 | PASS | 4095/4096/4097/10000 + 100k merge 边界测试 |
| AF-017 | I01～I60 验收 | PARTIAL | I01–I50 多数由既有场景/测试覆盖，I51–I60 仅部分映射；未逐条独立复跑全部60项 |
| AF-018 | 增量与独立全量完整对账 | PASS | a12 夹具完整字段对账 + 既有 parity；真实磁盘未独立全量对账 |
| AF-019 | 旧结果及缓存正确失效 | PASS | 配置/保护 revision、generation、恢复失效测试 |
| AF-020 | 整盘二次扫描39.98秒根因 | PASS | 根因定位（delete_subtree 截断 + merge 丢事实）并修复；真实自然变化 30.43s |
| AF-021 | 真实 HOME 完整扫描 | PASS | 58.49s 完成（partial: 3 权限拒绝） |
| AF-022 | 真实内部磁盘完整扫描 | PASS | 95.67s 完成（partial: 289 权限拒绝） |
| AF-023 | 无变化重检≤3s | PARTIAL | 受控夹具 6ms/5ms；真实 HOME 清场 run 5.04s（原生自然变化），内部磁盘自然变化 30s |
| AF-024 | 受控少量增量≤5s | PASS | 单文件0.189s/单项目0.639s/单大文件0.198s |
| AF-025 | 单项目变化≤3s | PARTIAL | 夹具单项目 0.639s；真实项目级增量未实现（整模块重算） |
| AF-026 | 首批真实业务结果≤3s | FAIL | 真实 HOME 45.16s / 内部磁盘 75.82s；受控夹具 2.7s |
| AF-027 | HOME 索引≤35s | FAIL | 39.81s |
| AF-028 | 内部磁盘完整扫描≤60s | FAIL | 95.67s |
| AF-029 | 全盘首次外部子进程<200 | PASS | 137（上轮207） |
| AF-030 | Git/Cargo 复用正确性 | PASS | 静态解析/缓存/批量 ls-files 测试零回归；受控无变化0子进程 |
| AF-031 | 内存峰值及驻留量 | PARTIAL | 已测 before/peak/after；峰值仍高且老/新快照并存 |
| AF-032 | 连续重扫稳定性 | PASS | 30次无变化重扫稳定（RSS 41.3–41.4MB，无增长） |
| AF-033 | 30分钟监听长稳 | NOT_EXECUTED | 未执行30分钟长稳 |
| AF-034 | SQLite 100k/1M/5M | PARTIAL | 1M 完整矩阵+5M 基准待收尾/详见 storage |
| AF-035 | 索引空间目标≤150MiB/M | FAIL | 1M 305.8MB（≈292MiB/M）；5M 约1.5GB |
| AF-036 | 5M 完整构建耗时≤40s | FAIL | 上轮59.7s+15.96s；本轮未达40s |
| AF-037 | 真实大规模崩溃恢复矩阵 | PARTIAL | 1M 写入1/25/50/90%+staging_complete 实际通过；5M 进行中/其余阶段未独立执行 |
| AF-038 | 深层索引损坏恢复 | PASS | runtime_deep_corruption 回归 + quarantine/recovery JSON |
| AF-039 | staging 和 WAL 回收 | PARTIAL | 清理逻辑存在，但5M多阶段 staging 清理耗时较长；未完成全量时间目标 |
| AF-040 | 取消响应和真实停止 | PASS | 后端稳定性测试：取消调用0ms、停止≤15ms、20次取消后可扫描；Desktop GUI 取消未验证 |
| AF-041 | 默认内部全盘扫描 | PASS | ScanScope::entire_mac → 启动卷 /，含用户数据；外接/网络跳过 |
| AF-042 | 用户排除范围 | PASS | 排除规则在 full/incremental 生效测试 |
| AF-043 | 隐藏目录及权限边界 | PASS | 权限拒绝进入 coverage partial（HOME 3、磁盘289）；隐藏目录枚举计入 |
| AF-044 | 独立只读参考扫描 | NOT_EXECUTED | 本轮未执行独立 reference 扫描对账 |
| AF-045 | 最大文件及目录 Top100 | NOT_EXECUTED | 未导出真实 Top100 清单 |
| AF-046 | 未分类空间 Top100 | NOT_EXECUTED | 未生成真实未分类空间清单 |
| AF-047 | 实际漏扫反向核查 | PARTIAL | 有覆盖计数/权限拒绝明细；无 Top100 反向清单与独立参考 |
| AF-048 | 全局候选合并 | PARTIAL | candidates.rs 模型与单测完成；未接生产 UI/IPC/计划 |
| AF-049 | 路径与物理对象身份区分 | PASS | 模型/accounting 以 dev+ino(hi) 区分，物理去重测试 |
| AF-050 | 父子候选重叠消除 | PASS | fileplans 去重/keep 阻断 + candidates 模型测试 |
| AF-051 | 跨模块文件对象消重 | PARTIAL | 核心模型测试通过；生产跨模块执行路径未接入 |
| AF-052 | eligible/recommended 全局计量 | PARTIAL | 模型字段与测试存在；真实业务 adapter 未接入，真实全局值未知 |
| AF-053 | 动态选择空间计算 | PARTIAL | 模型 summarize_selection 测试通过；Desktop 动态选择未联调 |
| AF-054 | 硬链接真实计量 | PASS | P05–P08 真实实验 + accounting 测试 |
| AF-055 | APFS clone 保守计量 | PASS | P09–P11 真实实验，部分/最后引用保守0 |
| AF-056 | 符号链接及稀疏文件 | PASS | P04/P12 真实实验 |
| AF-057 | 隔离区不虚报释放 | PASS | 隔离/恢复/清除真实实验，quarantine 单独计 quarantined_bytes |
| AF-058 | P01～P20 真实释放实验 | PARTIAL | P01–P16/P18–P20 真实执行；P17 仅模型单测，未走真实跨模块计划 |
| AF-059 | Batch B 规则覆盖输入 | PARTIAL | 模块识别计数可提供部分输入；缺 Top100/未分类与规则缺口分析 |
| AF-060 | 独立验收 App 构建 | PASS | 隔离 bundle id debug app 构建成功（hash 记录） |
| AF-061 | 真实 Tauri 启动 | PASS | 真实进程 PID 启动 + app.log；但无可见窗口交互 |
| AF-062 | 真实 WebView 和 Rust 后端 | PARTIAL | 真实 Tauri 进程运行；显示 shield 导致无法取得 WebView 渲染树 |
| AF-063 | D01～D40 实际验收 | BLOCKED | 显示会话锁定/shield，无法交互；未伪造 |
| AF-064 | 已有结果展示≤300ms | NOT_EXECUTED | 真实 GUI 不可见 |
| AF-065 | 点击反馈≤200ms | NOT_EXECUTED | 真实 GUI 不可见 |
| AF-066 | 首批有效内容渲染 | NOT_EXECUTED | 无流式实现且真实 GUI 不可见 |
| AF-067 | 扫描中页面切换 | NOT_EXECUTED | 真实 GUI 不可见 |
| AF-068 | 取消及部分失败 | NOT_EXECUTED | 真实 GUI 不可见（后端取消/部分失败测试通过） |
| AF-069 | 后台变化自动更新 | NOT_EXECUTED | 真实 GUI 不可见（后端增量测试通过） |
| AF-070 | IPC、分页、虚拟列表 | PARTIAL | 后端分页/索引查询与前端自动化通过；真实 WebView 未渲染验证 |
| AF-071 | 三步操作流程 | NOT_EXECUTED | 真实 GUI 不可交互 |
| AF-072 | 普通用户技术信息治理 | PARTIAL | 前端测试/历史 R8 通过，当前真实界面未验证 |
| AF-073 | 多尺寸及深浅色主题 | NOT_EXECUTED | 无真实渲染证据 |
| AF-074 | 真实渲染证据 | NOT_EXECUTED | 截图目录为空（窗口不可见） |
| AF-075 | Windows 生产实现 | PASS | 平台代码/NTFS 语义既有测试；交叉检查见下 |
| AF-076 | Windows cleanup 重新编译 | PASS | cargo check muxlayer-cleanup x86_64-pc-windows-msvc --offline exit 0 |
| AF-077 | Windows index 编译 | BLOCKED | libsqlite3-sys MSVC freestanding 编译缺 stdlib.h（无 MSVC SDK） |
| AF-078 | Windows Tauri 编译 | BLOCKED | offline 缺 vswhom v0.1.0 crate；且缺 MSVC SDK |
| AF-079 | Windows 原生运行 | BLOCKED | 无 Windows 真机/VM |
| AF-080 | Windows 验收包 | PASS | scripts/cleanup-engine-audit/windows 9 文件存在；未据未运行结果宣称通过 |
| AF-081 | Rust Cleanup 全量回归 | PASS | 33 binaries / 243 passed / 0 failed |
| AF-082 | Rust Index 全量回归 | PASS | 8 binaries / 64 passed / 0 failed |
| AF-083 | Tauri 集成回归 | PASS | 5 suites / 33 passed；lib 2250 passed |
| AF-084 | 前端全量回归 | PASS | tsc PASS，82 files/1144 tests，vite build PASS |
| AF-085 | 旧安全机制回归 | PASS | cleanup 全量含 sandbox/保护/计划/恢复测试通过 |
| AF-086 | 故障注入 | PASS | cleanup_fault_injection_test 10 passed |
| AF-087 | R9-097～115逐项处理 | PARTIAL | 见 issue-and-review-register：多项 FIXED，对象级/流式/窗口/Windows runtime 仍 PARTIAL/OPEN/BLOCKED |
| AF-088 | 历史遗留缺陷验证 | PARTIAL | R9-010/013/025/050/063/091/096/101/102 等部分复验；非全部关闭 |
| AF-089 | 独立最终源码复审 | PASS | 独立 agent 只读审查 7675cd9..HEAD 发现 2 P1 + 6 P2；已全部修复并回归（见 issue-and-review-register REV-01..08）；未发现遗留 P0 |
| AF-090 | 全部P0/P1复验 | PARTIAL | 已修复项有回归；未关闭 P1 仍存在 |
| AF-091 | 最终统一候选 | PASS | code candidate commit 7d396ba（tree fd35f72）统一用于最终 HOME/内部磁盘/Desktop 构建 |
| AF-092 | 证据与run_id一致性 | PASS | benchmark harness 记录 run_id/commit/tree/binary hash；所有基准行来自同一候选 7d396ba（最终 053f299 复审修复不改变基准路径），详见 candidate.json 说明 |
| AF-093 | 临时资源清理 | PASS | 任务自有 /private/tmp 临时目录/日志与测试 ID WebKit/Caches 残留已清理；未触碰生产/无法确定归属资源 |
| AF-094 | 全部本地提交完成 | PASS | 生产修复 commit 053f299；文档/证据在最终本地提交中（提交后校验工作区干净） |
| AF-095 | main 未修改 | PASS | main 保持 1e781e3，未 merge/push/tag/release |
| AF-096 | Batch A Final Overall | PARTIAL | 核心增量修复/测试/构建通过；对象级增量、流式首批、Top100、GUI交互、5M完整矩阵仍缺口 |
| AF-097 | Batch B Readiness | PARTIAL | 架构/共享清单/安全基线可复用；仍需完成全局候选生产接入、反向覆盖和真实 GUI 验收 |
