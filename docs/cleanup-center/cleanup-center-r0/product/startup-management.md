# 启动项与后台服务管理（Startup Management）

> 依据：`research/pearcleaner.md`（Services Manager 用 `launchctl`/embedded plist；不做模拟禁用）、`research/tencent-lemon.md`（旧 LSSharedFileList 在 13+ 失效）、`validation/feasibility-results.md` V4（`launchctl list` 593 条、`launchctl print gui/<uid>` 可读、`sfltool` 存在但未测）、`architecture/macos-integration.md`。**阶段：R6；R1–R5 不实现、不在导航中出现入口。** 本节给出研究与独立判断（含是否值得做）。

## 1. macOS 启动/后台机制（需区分的类别）

| 机制 | 位置/API | 管理方式 | 权限 | R0 已知/未知 |
| --- | --- | --- | --- | --- |
| 登录项 Login Items（`SMAppService`/Background Task Management） | 系统设置 › 通用 › 登录项与扩展；`SMAppService`（macOS 13+）；BTM 数据库（`sfltool dumpbtm` 需权限，未验证） | 只能通过 `SMAppService`（应用自身已注册项？第三方应用不能替其他应用开关？实际用户可在系统设置开关；程序化启用/禁用需相应权限/用户批准） | 用户 → 系统设置确认 | `sfltool` 存在；`sfltool dumpbtm` 权限与输出 `UNKNOWN` |
| 传统 LaunchAgent（用户级） | `~/Library/LaunchAgents/*.plist`；`launchctl list / print gui/<uid> / bootstrap gui/<uid> / bootout gui/<uid>` | `launchctl` 加载/卸载；系统登录时自动加载 plist；禁用应在登录项设置或 launchctl？macOS 现代通过 `launchctl disable gui/<uid>/<label>`? 行为与持久化 `UNKNOWN` | 用户目录可写（V4 权限可读）；launchctl gui 域当前用户可操作（`launchctl print gui/<uid>` 可读） | 可读列表（V4 实测 7445 行） |
| 传统 LaunchDaemon（系统级） | `/Library/LaunchDaemons/*.plist`、`/System/Library/LaunchDaemons` | `launchctl bootstrap/bootout system` | **root** | `/Library/LaunchDaemons` 可读（V4），写/管理需 admin → 本产品不做 |
| 第三方 Privileged Helper | `/Library/PrivilegedHelperTools/<id>` + LaunchDaemon plist | 通常由应用自身安装/卸载（SMAppService.daemon/旧 SMJobBless） | root | 只读展示 + 官方卸载器引导 |
| System Extension / Network Extension | 系统设置 › 登录项与扩展 / `systemextensionsctl list` | 系统设置或应用自身请求 | 用户确认 + 应用签名 | 不归本专项（网络扩展属 Network Center 范畴，不改） |
| 应用内注册项（App 内设置「开机启动」） | 应用偏好 / LaunchAgent / SMAppService / 旧 `LSSharedFileList`（13+ 失效，Lemon 教训） | 由应用自身 API 控制 | 用户 | 不可统一管理 → 只展示关联 LaunchAgent/SMAppService 线索 |
| 旧式登录项 `LSSharedFileList` | 已废弃（macOS 13+ 返回空） | — | — | 不采用（Lemon 教训） |

## 2. 产品设计（若 R6 纳入）

- **定位**：只读发现 + 关联应用 + 打开文件位置 + 运行状态 + 签名/开发者信息 + 判断「明确残留（应用已不存在且 plist Program 指向不存在路径）」；**不提供「删除 plist 模拟禁用」**。
- 页面：应用 › 启动项（R6 子视图）或设置；字段：名称/Label | 类型（Login Item/LaunchAgent 用户/LaunchDaemon 系统/Helper/未知）| 关联应用（由 `Program`/`ProgramArguments[0]` 路径反查 app bundle id，或 Label 命名空间）| 文件位置 | 是否运行（`launchctl print gui/<uid>/<label>`/`launchctl list` 输出解析）| 开发者/签名（对 Program 指向的二进制 `codesign`）| 状态（运行中/已加载未运行/未加载/残留/未知）。
- 操作：
  - 查看/打开文件位置（Finder）
  - 查看运行状态（只读）
  - 若在系统管理范围（Login Items）：按钮「打开系统设置 › 登录项与扩展」（引导用户自行开关）；不模拟。
  - 用户 LaunchAgent：引导用户在系统设置/应用内关闭；R6 可评估提供「通过 `SMAppService`/launchctl 禁用用户自己的 LaunchAgent」的高风险操作——需独立论证与测试，默认 **不做**；绝不通过删 plist 模拟禁用成功（规格十五明确）。
  - 明确残留（应用不存在 + Program 路径不存在 + 非系统 label）：只读展示 + 允许「移入隔离区」（备份 plist 再删除，需用户确认；不影响系统；若已加载先提示用户 `launchctl bootout` 由用户执行）——R6 再决定是否实现删除；即使实现，只有用户级 `~/Library/LaunchAgents`。
  - 系统级 `/Library/LaunchDaemons`、`/Library/PrivilegedHelperTools`、系统扩展：只读展示 + 官方卸载器/系统设置指引；不修改权限、不 bootout（需 root）。
- **失败/权限**：无法读取的目录/需权限信息 → 标「需要管理员权限/未知」；不尝试提权；不显示「已禁用」除非通过系统 API 确认。
- **恢复**：隔离 plist 可恢复（若做了隔离删除）；系统设置中的开关变更由系统负责。

## 3. R0 评估结论：R6 是否纳入？

| 判断维度 | 结论 |
| --- | --- |
| 用户价值 | 中（开发者会遇到残留 LaunchAgent/Helper，但高频场景是开发清理/卸载/磁盘） |
| 复杂度/风险 | 高：macOS 13+ 引入 BTM/SMAppService 后，第三方启动项的统一「启停」没有稳定的公开 API；程序化 disable 易造成误操作/系统不一致；需要大量真实 macOS 版本矩阵验证 |
| 与卸载的关系 | 「卸载后残留服务」可由应用卸载的 LaunchAgent/Helper 识别（R3）与官方卸载器引导覆盖 80% 需求 |
| 结论 | **DEFER 到 R6，且 R6 第一版只做「只读视图 + 官方/系统设置引导 + 用户级明确残留的可恢复清理（可选）」**；不做系统级启停、不删系统 plist、不装 Helper。是否最终上线取决于 R6 的 macOS 27 实测（`SMAppService`/`sfltool` 权限与行为） |

## 4. 未验证假设（`UNKNOWN`）

1. `sfltool dumpbtm` 在 macOS 27 普通用户权限下是否可读（Btm 数据）；若不可读，登录项只能引导系统设置。
2. `SMAppService` 能否由 MuxLayer（不属于其他应用）查询/修改其他应用的注册项（预期不能；未验证）。
3. `launchctl disable gui/<uid>/<label>` 的持久化语义与跨登录行为（Apple 文档对 GUI 域支持有限；未验证）。
4. `launchctl print gui/<uid>` 输出格式解析稳定性（V4 仅读行数）。
5. R6 前不得声称支持；R6 需新增实测任务与权限验收。

## R0.1 决策落盘（D5）

- 启动项及后台服务管理**后置到 R6 评估**；优先只读发现与状态展示；是否提供修改、禁用及移除功能需后续独立评估。
- **第一版（含 R1）不暴露尚未实现的启动项管理入口**（无占位 Tab、无 Coming Soon、无禁用按钮；完整产品原型也不出现虚假可操作入口）。
- 继续禁止通过删除 plist 模拟系统级禁用成功；不在 R1/R6 评估外请求 root、Helper、系统权限或改动系统设置；系统/网络扩展归属现有 Network Center 范畴，不由清理中心修改。
