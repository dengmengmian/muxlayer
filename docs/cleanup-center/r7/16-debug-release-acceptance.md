# Debug / Release 验收矩阵与阻塞记录

## 1. 最终候选构建（clean commit `30c06bf`）

| 项目 | Debug | Release |
|---|---|---|
| 构建命令 | `npx tauri build --debug --bundles app --config '{...identifier...,createUpdaterArtifacts:false}'` | 同左去 `--debug` |
| 退出码 | 0 | 0 |
| App 大小 | 178.40 MiB | 53.32 MiB |
| 主二进制 SHA-256 | `4954fb2af9c5be7ce3bd8c50fdfd32221a24354172a411864d122d9ba620c948` | `8a89cd2ff21d9caa64c286bd44c4e4dc001010f3d48ae2d2444ef6800e1f7c75` |
| Info.plist bundle id | `com.mengmian.agentgate.cleanup-r7-acceptance` | 同 |
| 测试隔离差异 | 独立 bundle id + 编译期 `MUXLAYER_DATA_DIR_ID`；未改核心安全逻辑 | 同 |
| GUI 验收状态 | **BLOCKED**（macOS 锁屏） | **BLOCKED**（macOS 锁屏） |
| 工程/自动化测试 | PASS | PASS（同一源码；Release 构建完成） |

## 2. 最终候选阻塞证据（外部）

- 时间：2026-12-30 01:05（本机）；`stat -f%Su /dev/console` = `mengmian`，`u.front()` = `frontmost pid=560 name=loginwindow bundle=com.apple.loginwindow`；屏幕截图显示登录用户 `mengmian` 的密码输入框（“键入密码”）。
- 尝试 `caffeinate -u -t 2` 唤醒显示后前台仍为 loginwindow；启动最终 Release app 后 `NSRunningApplication.activate` 返回 true，但前台仍为 loginwindow；AX dump 仅返回嵌套 AXApplication/AXMenuBar（154,269 字节，无 AXWindow/AXWebArea/清理中心），新进程 `r.wait_app_ready` 超时。
- 约束：任务禁止绕过/修改系统安全设置；没有用户密码，不能也不应猜测或绕过登录认证。因此**停止最终候选 GUI 验收**，未伪造结果。

## 3. 已完成的真实验收（pre-final 工作树/binary，非最终 clean commit）

以下结果来自提交前未提交工作树构建的 Debug 二进制（早于最终审计修复 commit `30c06bf`；evidence 记录 `commit=ffe7099 dirty=true` 与各自 binary SHA）：

| 场景 | 结果 | 二进制 SHA | 关键数据 |
|---|---|---|---|
| R7-SCOPE-01 (Debug) | **33/33 PASS** | `2568bebe…` | 全新默认整个 Mac；Home/卷/目录/去重/排除；部分权限覆盖；软链不穿越；large/dupes 复用；3 副本移 1 留 2；隔离→恢复；generation 失效；重启保留自定义范围；生产 sentinel 0；fixture 无数据丢失 |
| R7-MEM-01-DEBUG | **13/13 PASS** | `9a6c1efb…` | 主进程峰值 210.2 MiB、稳态 183.5 MiB；WebKit 峰值 391.0 MiB；缓存刷新中位 514.5ms；退出资源释放；sentinel 0 |
| R7-REAL-FULLDISK-DEBUG | **20/21 PASS** | `c456521d…` | 4,297,061 文件 / 851,533 目录 / 654GB；权限部分结果 930；云占位 53,372；large 复用 1.168s；dupes 复用 367.5s（111 组/53 硬链接/2,905 候选）；主进程峰值 745.3 MiB；sentinel 0。唯一 FAIL 为脚本阶段检测条件错误，已修复未重跑 |
| R7-PERF-RELEASE-30000（旧 Release 构建） | 部分通过 | 旧构建 | disk 1853ms、large reuse 581ms、dupes reuse 840ms PASS；feedback 250.7ms（AX 基线未扣）与 revisit 1388ms（overview 缓存前）FAIL；cancel 因脚本按钮标签错误中断；脚本均已修，最终未重跑 |

证据截图（脱敏/测试 fixture）：`docs/cleanup-center/r7/evidence/screenshots/`（R7-SCOPE 10 张 + 真实全盘覆盖 1 张）。真实大文件/重复/智能清理截图可能含私人文件名，未提交。

## 4. 完整矩阵状态（诚实记录）

| 模块 | 历史检查数 | pre-final Debug | 最终 Debug | 最终 Release | 状态 |
|---|---:|---|---|---|---|
| R2.3 开发者清理 36 场景 | 36 | 仅子集/文档，未在最终候选 | 未运行（锁屏） | 未运行 | PARTIAL |
| R3 软件卸载 | 86 | 未运行最终 | 未运行（锁屏） | 未运行（锁屏） | NOT_RUN_FINAL |
| R4 智能清理 | 75 | 仅真实全盘只读冒烟完成 | 未运行（锁屏） | 未运行（锁屏） | NOT_RUN_FINAL |
| R5 磁盘分析 | 42 | Scope+真实全盘覆盖 | 未运行（锁屏） | 未运行（锁屏） | PARTIAL |
| R5 大文件 | 36 | Scope 复用+真实全盘 | 未运行（锁屏） | 未运行（锁屏） | PARTIAL |
| R5 重复文件 | 63 | Scope+核心逐字节+真实全盘只读 | 未运行（锁屏） | 未运行（锁屏） | PARTIAL |
| R6 启动项只读 | 29 | 未运行；脚本焦点修复已做 | 未运行（锁屏） | 未运行（锁屏） | NOT_RUN_FINAL |
| CROSS / SFTOOL / Q / REAL / UI / STAB | 25/14/19/20/17/28 | 部分历史脚本未跑；SFTOOL 源码静态扫描逻辑修复 | 未运行 | 未运行 | PARTIAL/NOT_RUN_FINAL |
| R7 Scope | 33 | 33/33 PASS | 未运行 | 未运行 | PARTIAL |
| R7 Memory | 13(+新增 3) | 旧 13/13 PASS | 未运行 | 未运行 | PARTIAL |
| R7 Perf 30k | 7 | 未运行最终 | 未运行 | 旧构建部分通过 | PARTIAL |
| R7 Real full disk | 21 | 20/21 PASS（脚本 bug 已修） | 未运行 | 未运行 | PARTIAL |
| R7 缓存/安全/DB/隔离 | core/Tauri/frontend | 自动化测试最终全通过；隔离真实破坏性仅 Scope 子集 | 同 | 同 | PARTIAL（未全量故障注入/负控） |
| 工程检查 | — | 最终候选全部通过（见 00） | PASS | PASS | PASS |

## 5. 结论

- 最终候选 Debug/Release 二进制已从干净提交真实构建且 SHA 记录；但最终候选 GUI 验收因锁屏外部阻塞未完成。
- 历史完整矩阵（R2.3 36 / R3–R6 454 项）未在最终候选重放，未以任何单元测试冒充真实 Desktop 场景。
- `DEBUG_DESKTOP_ACCEPTANCE=PARTIAL`、`RELEASE_DESKTOP_ACCEPTANCE=BLOCKED`、`FULL_PRODUCT_ACCEPTANCE=PARTIAL`；不得宣称 R7/整体 CLOSED。
