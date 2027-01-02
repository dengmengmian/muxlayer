# 问题与风险登记（最终状态）

## 未关闭（OPEN）

| ID | 级别 | 问题 | 影响/证据 | 状态/下一步 |
|---|---|---|---|---|
| OPEN-01 | P1 | Directory Disk 节点级增量未实现 | 每次变更完整派生 Disk 快照（HOME 2.9s/内部盘 4.3s） | OPEN；需局部子树补丁与共享子树 |
| OPEN-02 | P1 | Large 文件对象级增量未实现 | 受影响时重读共享大文件清单；仅模块级跳过 | OPEN；需对象级差异/复用 |
| OPEN-03 | P1 | Workspace/Repository/Asset 级增量与依赖图未完整实现 | 仅项目闭包/规则/指纹组；资产分析未接 | OPEN；Batch B 依赖追踪 |
| OPEN-04 | P1 | 全局选择→统一计划/执行/隔离恢复未贯通；P21–P30 未执行 | 全局视图仅展示/选择状态；fileplans 仍是唯一执行路径 | OPEN；接入 fileplans 并执行 P21–P30 |
| OPEN-05 | P1 | 真实反向覆盖残余未闭合（dev 15 / HOME 573 / internal 1482） | 单轮参考 walk 在索引后执行，未证明全为自然变化；无静态快照双扫 | OPEN；需同步快照/两轮参考/逐项解释 |
| OPEN-06 | P1 | 真实扫描性能/内存未达目标 | dev 18.57s>15；HOME 索引 37.5/44.3s>35、完整 62.86s>45；internal 91.16s>60；RSS 310/828/1098MiB；HOME 子进程 206>200 | OPEN；优化真实索引/内存/子进程 |
| OPEN-07 | P1 | 真实 Desktop D01–D40 0/40 BLOCKED | 锁屏 + 无真实 WebView 自动化；仅构建/进程启动 | OPEN（外部环境）；需解锁或实现安全测试 WebView 控制 |
| OPEN-08 | P1 | Windows index/Tauri 编译及原生运行 BLOCKED | 无 MSVC SDK（libsqlite3-sys stdlib.h）、离线缺 vswhom、无 Windows VM | OPEN（外部环境）；需 Windows/CI SDK 环境 |
| OPEN-09 | P2 | Smart 规则时间阈值只按 day bucket 失效 | 跨日外的年龄阈值跨越无事件不会重算 | OPEN；可加时间阈值依赖 |
| OPEN-10 | P2 | P17/P21–P30 真实物理/全局计划实验不足 | P17 仅 model；P21–P30 NOT_EXECUTED | OPEN；随全局计划接线补齐 |
| OPEN-11 | P2 | Coverage 未分类/资产识别为路径启发式，可清理/保护资格 unknown；10 类 Top100 仅部分生成 | 不能据此自动清理或宣称规则覆盖完整；缺少未识别资产/应用数据/缓存/不可清理/受保护/重复组专用 Top100 | OPEN；Batch B 规则/资产/保护与重复组 Top100 只读研究 |
| OPEN-12 | P2 | 真实基准仅 1 轮、缓存状态 WARM/UNCONTROLLED、无冷缓存；未做 3 轮中位数/范围 | 真实数字有波动（如 HOME nochange 自然变化） | OPEN；多轮与 CPU/缓存记录 |
| OPEN-13 | P2 | Tauri 反斜杠/大内存峰值未做 heap 逐对象归因；新旧快照同存成本未隔离 | 仅 RSS 观测，不能给精确对象占比 | OPEN；heap profile |
| OPEN-14 | P3/边界 | nlink 不准确文件系统的 representative/identity 假设 | 低信任 FS 多 entry 只返回 rep；不影响授权路径 | OPEN/记录边界 |
| OPEN-15 | P3 | Clippy 仍有 99 条既有/警告（含少量新增测试 warning），未清零 | clippy exit 0；非阻塞 | OPEN/可选清理 |

## 已修复/已验证（本轮）
REV-01..06/08（见 26-independent-review.md）、P01–P20 物理释放、v5 索引性能/空间/崩溃矩阵、流式预览、项目/规则/指纹增量、全局候选适配、只读 coverage 工具、30 分钟 soak 等。

> 状态矩阵计数：OPEN_P0=0、OPEN_P1=8（OPEN-01..08）、OPEN_P2=5（OPEN-09..13）、OPEN_P3=2（OPEN-14..15）。
