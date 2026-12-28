# 应用卸载（Application Uninstaller）

> 依据：`research/pearcleaner.md`、`research/tencent-lemon.md`、`validation/feasibility-results.md` V4、`security/application-ownership.md`、`architecture/recovery-design.md`。阶段：**R3**（R1 不交付应用卸载/残留/应用规则；R0.1 决策 D9 深度卸载默认保护个人数据）。

## 1. 定位

普通用户能看懂、开发者能信得过的 macOS 应用卸载：**精确证据可确认、启发式必须确认、共享/系统/个人数据永不默认**。不引入 root Helper；不自动运行官方卸载器；不复制 Pearcleaner 的视觉/代码（Commons Clause）。

## 2. 应用列表（字段与来源）

| 字段 | 来源 | 缺失时行为 |
| --- | --- | --- |
| 应用图标 | `NSWorkspace.iconForFile` / `AppIcon`（现有网络中心 AppIcon 思路）或从 `.app` 取 icns | 首字母占位 |
| 名称 | Info.plist `CFBundleDisplayName` / `CFBundleName` / 文件名 | 用文件名 |
| 版本 | `CFBundleShortVersionString` / `CFBundleVersion` | 未知 |
| 开发者 / Team | Info.plist `NSHumanReadableCopyright`？不可靠；`codesign -dv` TeamIdentifier + 签名证书名（可选） | 未知（不伪造） |
| Bundle ID | Info.plist `CFBundleIdentifier` | 无 Bundle ID 的 app 标「无法精确识别关联」，不进入深度卸载 |
| 安装位置 | 扫描路径 | — |
| 安装来源 | 启发式：`/Applications` + `_MASReceipt` → App Store；Homebrew Caskroom receipt 路径（`/opt/homebrew/Caskroom/<token>` 或 `/usr/local/Caskroom` 存在对应记录）；PKG 收据（`pkgutil --pkgs` 中存在 bundle id 或包名匹配）；否则「未知/手动」 | 「未知」（不编造） |
| 应用本体大小 | 扫描 bundle 目录（逻辑/分配；见 accounting） | — |
| 关联文件大小 | 仅已确认归属项之和；另列待确认/共享 | 未知显示 — |
| 运行状态 | `lsappinfo`/NSRunningApplication（V4 可读） | 未知 |
| 最近使用时间 | `mdls kMDItemLastUsedDate`（可选） | 未知（不伪造） |
| 官方卸载器 | 检查 bundle 内已知卸载器文件名/Info.plist（谨慎、需实测表）；或应用类型已知（如系统设置存在） | 「未发现」 |
| 系统应用 | 路径在 `/System/Applications` 或 bundle 属 Apple 签名（`codesign` TeamIdentifier=not set 且 identifier com.apple.*） | — |
| 是否可卸载 | 组合：系统应用/当前 MuxLayer/运行中/无权限 | 展示原因 |
| 是否需要额外权限 | 关联项包含 `/Library/...` 或 `/Applications` 不可写 | 标「需要管理员权限（跳过）」 |

- 发现来源：`/Applications`、`~/Applications`（含子目录，跳过 symlink 循环）、用户自定义额外目录（设置）；**不依赖 Spotlight**（`mdls` 仅补充字段）；不用私有 LaunchServices。
- 同名/多版本：全部保留为独立行（按路径 + Bundle ID）；同一 Bundle ID 多副本在卸载时提示「另有 N 份同 Bundle ID 应用，关联数据可能共享」→ 关联文件标记「共享/需确认」，不自动勾选。
- 搜索/排序/筛选：搜索（名称/开发者/Bundle ID/路径）；筛选（全部/用户安装/App Store/Homebrew/运行中/有残留）；排序（名称/大小/最近使用/关联大小）；批量选择仅允许 `batchEligible` 项：非系统应用、非 MuxLayer 自身、非受保护（凭据类）、未运行、无需官方卸载程序；共享数据应用可进入批量但共享容器禁止删除并在计划中警告；受保护/运行中/官方应用复选框禁用并显示原因。批量选择后的选择/金额/风险提示随筛选/模式同步更新；隐藏已选需显式提示并可取消。

## 3. 卸载模式

| 模式 | 默认勾选 | 用户可加选/取消 | 说明 |
| --- | --- | --- | --- |
| 普通卸载 | **仅应用本体** | 可取消任何项；勾选缓存/日志等可逐项 | 保留个人数据/偏好/容器；官方卸载程序应用的本体禁用（仅引导官方流程） |
| 深度卸载 | **应用本体 + 缓存 + 日志 + HTTPStorages**（A 类），其余全部默认未勾选 | 偏好设置、沙盒容器（Containers）、Application Support/用户数据、Group Containers（禁止删除）、登录项、辅助组件、无法确认归属项均**默认不勾选**，需逐项确认（D9） | 「深度」不等于全删；共享容器禁止删除；个人文档、聊天记录、密码库、浏览器 Profile、登录数据、账户、数据库、凭据、不确定项**永不默认** |
| 自定义卸载 | 仅应用本体（默认可取消） | 所有已列出项按类别展开；每项显示路径、大小、证据、风险、默认状态 | 取消应用本体后操作名称变为「清理相关文件」，结果/历史不得呈现为卸载；不会出现「只勾缓存却执行完整卸载」 |
| 已卸载残留 | **全部不勾选**（精确/启发式均需手动选择） | 精确证据项与启发式项逐项手动勾选（启发式标「默认不选 · 建议保留」） | 无法 100% 证明无主；可能来自未挂载外置盘/被移动应用/同名版本；走隔离区 |

- 操作流程：Inspector 勾选 →「卸载选中项…」→ 确认弹窗（分区列出：必选本体、可确认缓存/日志、用户确认的 D 类；说明移入隔离区未释放；不删钥匙串/个人文档/共享容器；系统级项跳过；应用运行中则提示先退出）→ 执行 → 结果页（隔离占用 + 恢复提示）→ 历史。
- 官方卸载器：若检测到 → **应用本体不可通过我们的流程移除**（复选框禁用，标记「请使用官方卸载程序」）；主操作/提示引导「打开官方卸载程序」；只允许用户逐项清理缓存与日志（操作名称「清理相关文件」，按钮「清理相关文件…」）；不自动 `exec` 卸载脚本。结果必须说明「删除应用本体不代表驱动/系统扩展已卸载」；用户自行运行官方卸载后回来重扫残留。
- 未运行要求：应用运行中时**所有项禁用、不可勾选**（不自动 terminate），提示先退出应用后再卸载或清理；运行中应用的批量复选框禁用并说明原因。
- 权限：`/Applications` 通常可写（用户管理员组）；`/Library/LaunchAgents`、`/Library/Application Support` 等系统级路径需 admin → 计划阶段 `Blocked(admin_required)` 展示；不请求 root。`~/Library` 全部用户可写（TCC 保护的容器可能 EPERM → skip）。
- 卸载后的 LaunchServices：应用本体移走后系统自动更新；恢复时 rename 回来即可（R3 验证是否需 `lsregister`；R0 未测，标 `UNKNOWN`）。

## 4. 软件关联文件：目录与证据模型（核心）

> **原则：目录名不是证据。** 精确证据见 `security/application-ownership.md`；下表是「候选发现位置 → 匹配方式 → 证据等级 → 默认行为」的完整矩阵。

| 候选位置 | 发现方式 | 可接受证据（L1 精确 / L2 强 / L3 启发式） | 默认勾选 | 删除风险/备注 |
| --- | --- | --- | --- | --- |
| `/Applications/<App>.app`、`~/Applications` | 应用发现 | 应用本体路径（L1） | 必选（隔离） | 需检查运行中；系统应用禁止 |
| `~/Library/Caches/<bundle_id>` | 目录名 == Bundle ID | L1 精确（且目录名合法 reverse-DNS；应用已卸载时仍可精确对应） | ✅（A 类，深度默认） | 可再生；运行中跳过 |
| `~/Library/Logs/<bundle_id>` | 目录名 == Bundle ID | L1 精确 | ✅（深度默认） | 可再生 |
| `~/Library/HTTPStorages/<bundle_id>` | 目录名 == Bundle ID | L1 精确 | ✅（深度） | 可再生 |
| `~/Library/WebKit/<bundle_id>` | 目录名 == Bundle ID | L1 精确 | ❌（默认不选，逐项） | 可能含站点数据/登录态 |
| `~/Library/Preferences/<bundle_id>.plist` | 文件名 == Bundle ID.plist | L1 精确 | ❌（D 类逐项；深度默认不勾选） | 用户配置；`ByHost` 变体同名但属主机级 → 仅展示不默认 |
| `~/Library/Saved Application State/<bundle_id>.savedState` | 前缀 == Bundle ID | L1 精确 | ❌（逐项；默认仅本体/缓存/日志/HTTP） | 窗口恢复状态；保守默认不勾选 |
| `~/Library/Application Support/<bundle_id>` | 目录名 == Bundle ID | L1 精确 | ❌（D 类逐项；深度默认不勾选） | 可能含用户项目/数据库/聊天；必须逐项 |
| `~/Library/Application Support/<App Name>` | 目录名 == 应用显示名 | L2/L3（名称相似） | ❌（默认不选） | 名称可能通用（如 "Notes"）→ 仅展示为「名称相似需确认」 |
| `~/Library/Containers/<bundle_id>` | 目录名 == Bundle ID + 读 `.com.apple.containermanagerd.metadata.plist` 的 `MCMMetadataIdentifier` | L1 精确（元数据匹配）；无元数据时 L2（目录名精确） | ❌（D 类逐项；深度默认不勾选；沙盒个人数据默认保护） | 沙盒应用数据（账户/本地数据）；可能含个人文档；**需实测可读性** |
| `~/Library/Group Containers/group.*` | 应用 entitlements 的 `com.apple.security.application-groups` 列出 group id → 匹配同名容器 | L1 仅当**没有其他已安装应用**也声明该 group（跨应用扫描所有 entitlements）；否则「共享」 | ❌ / 共享禁止 | 共享容器默认禁止删除；残留分析时需证明无任何其他应用使用 |
| `~/Library/LaunchAgents/<label>.plist` | plist `Label` == bundle id 前缀 或 `Program`/`ProgramArguments[0]` 位于该 app bundle 内 | L1（Program 指向 Bundle 内）；L2（Label 含 bundle id） | ❌（D 类逐项；深度可让用户选） | 只删 plist（不 launchctl unload？R3 不做系统服务操作；若 agent 正在运行需提示用户重新登录）；只读编辑 |
| `~/Library/Application Scripts/<bundle_id>` | 目录名 == Bundle ID | L1（沙盒脚本目录） | ❌（D 类） | 可能含用户脚本 |
| `~/Library/Logs/DiagnosticReports/<App>*.ips` | 文件名前缀 == 应用名 | L3 启发式 | ❌ | 崩溃报告可以保留；不默认 |
| `/Library/Application Support/<bundle_id>`、`/Library/Caches/<bundle_id>`、`/Library/LaunchAgents`、`/Library/LaunchDaemons`、`/Library/PrivilegedHelperTools`、`/Library/Preferences` | 目录/文件匹配（同上证据） | L1/L2 但位于系统级路径 | 禁止自动 | `Blocked(admin_required)`；只读展示 + 引导官方卸载器/系统设置 |
| pkg 收据（`/var/db/receipts` / `pkgutil --pkgs`） | `pkgutil --pkg-info` 的 package id 匹配 bundle id 或已知规则 | L1 若 package id == bundle id 且无其他应用共用；否则待确认 | ❌（展示，删除收据需 admin） | 收据在 `/var/db/receipts` 需 root → 不删；R3 仅用于识别来源/引导 |
| Homebrew Cask 应用 | `/opt/homebrew/Caskroom/<token>/`（或 `/usr/local/Caskroom`）+ `brew list --cask` | 来源识别（不用于删除） | — | 卸载引导 `brew uninstall --cask <token>`（由用户运行，不是我们执行；R3 可展示命令文案复制） |
| 名称相似 / 公司名 / TeamID 推断项 | 在 `~/Library/Application Support`、`Caches`、`Preferences` 中按应用名/公司名/TeamID 搜相似目录 | **L3 启发式** | ❌ 默认不选、逐项确认、不批量 | 误判风险最高；仅展示并标「仅名称相似，未找到归属证据（建议保留）」 |

- **关联扫描顺序（R3 实现）**：① 精确约定路径（bundle id 目录名列表）→ ② 容器元数据验证 → ③ entitlements app groups 交叉检查其他应用 → ④ LaunchAgents plist 读内容匹配 → ⑤ pkg/brew 记录（来源）→ ⑥ 在限定目录内做名称相似扫描（仅展示、标启发式、上限 50 项）。每一步产出带 `evidence`/`confidence`/`checked_by_default` 的项。
- **共享保护**：任何 Group Container / 目录被其他已安装应用（不同 bundle id）的 entitlements 或启动代理引用 → 标「共享，禁止删除」；同 TeamID 不构成「专属」证据（单独禁止用 TeamID 推断共享项可删）。
- **动态/无法识别项**：不猜测（如 `~/Library/Application Support/<Vendor>` 厂商共享目录、浏览器配置目录）→ 若被多应用共用 → 禁止；未知 → 仅提示「无法确认归属」不做任何建议。

## 5. 特殊软件类型

| 类型 | 识别 | 处理策略 |
| --- | --- | --- |
| 普通 `.app` | DMG/手动安装 | 标准流程 |
| App Store 应用 | `Contents/_MASReceipt/receipt` 存在 | 本体可移入隔离；容器/偏好逐项；提示 App Store 重新下载可恢复；沙盒容器数据属用户数据不默认 |
| Homebrew Cask | Caskroom 记录存在 | 展示「建议通过 Homebrew 卸载」+ 可复制命令；仍提供隔离卸载本体（不删 Caskroom 记录——残缺记录由 brew 管理，提示用户用 brew 清理） |
| Homebrew Formula（非 .app） | 不在应用列表（R3 范围外；R5+ 可加「Homebrew 包」只读视图，不自动卸载） | DEFER |
| PKG 安装软件 | `pkgutil --pkgs` 存在匹配收据 | 提示可能安装了后台 LaunchDaemon/收据（需管理员）；提供官方卸载器/厂商说明引导；我们只处理用户级文件与 app 本体（如可写） |
| Electron 应用 | `Contents/Frameworks/Electron Framework.framework` 或 `Resources/app.asar` | 关联数据多在 `Application Support/<App Name>`（L2 名称，需确认）；`Caches/<bundle_id>` 仍精确可清 |
| 多版本共存 | 同 Bundle ID 或同名不同路径 | 全部列出；关联数据标共享；卸载一个版本时不删可能共用的偏好/Support → 仅本体隔离 |
| 含 Helper 的应用 | bundle 内 `Contents/Library/LaunchDaemons`、`LoginItems`、`PrivilegedHelperTools` | 不自动删系统级 helper；提示退回官方卸载器；LaunchAgent 用户级按证据处理 |
| 含系统扩展/网络扩展 | `Contents/Library/SystemExtensions` / NetworkExtension 签名 | 只提示：需在应用内或系统设置停用扩展；删除 app 不能保证卸载扩展；不自动操作 |
| VPN/代理/安全软件 | 含 Network Extension/Helper/内核扩展或已知类别（安全类需人工审核表） | 强烈建议官方卸载器；不默认批量；不自动删除配置 |
| 含驱动/虚拟机的软件 | 内核扩展/背景 helper/Docker 类（Docker.raw 等） | 不自动删除 VM 磁盘/数据卷（Docker.raw 等标记为应用数据永不默认）；建议官方卸载（Docker Desktop 自带卸载器） |
| 数据库服务 | 数据目录（/usr/local/var、~/Library/Application Support 等） | 数据库文件不可再生 → 永不默认；仅提示 |
| 开发 IDE | 含插件目录/配置大 | 配置/插件/workspace 数据逐项 D 类；不默认；明确提示可能丢失设置 |
| 浏览器 | 配置/用户资料受保护 | 浏览器本体可卸载（需退出）；用户资料/配置永不默认；不提供「清理浏览器资料」 |
| 即时通信 | Slack/IM 数据目录可能含聊天记录/登录态 | 数据目录标「可能含聊天记录」→ 禁止默认 + 强提示；仅缓存可清；本体卸载时保留数据默认 |
| 1Password/密码库 | 敏感类内置规则表（bundle id 名单） | 禁止自动/深度默认；仅允许用户逐项手动确认；提示密钥可能存于 Keychain（永不碰） |

## 6. 已卸载软件残留

- **如何判断确实不存在**：收集全部已安装应用的 Bundle ID 集合（全磁盘扫描 /Applications、~/Applications、用户目录 + `mdfind kMDItemContentType == com.apple.application-bundle` 可选）+ 系统应用清单（`/System/Applications` 等 + `com.apple.*` 命名空间视为系统）；候选目录名/文件名符合精确 Bundle ID 格式且不在集合中；同时排除「临时未挂载外置卷/Time Machine 备份」情况（R3 无可靠证据 → 标「需确认」）。
- **应用被移动/位于外置盘**：安装清单覆盖所有卷的 Applications？R3 只扫描本地卷；外置盘未挂载无法确认 → 残留项一律标「可能来自未挂载卷，需确认」；精确项也不默认，需用户勾选（规则：残留永不默认勾选）。
- **多版本**：同 bundle id 任一版本存在 → 非残留。
- **共享目录**：Group Containers 只在证明无其他应用使用后才列为残留候选；共享/厂商目录永不列。
- **用户备份**：名字含备份语义（`Backup`/`旧`等）不靠名字判断；启发式项默认保留；用户文档目录根本不扫。
- **不确定残留的展示**：「疑似残留（未找到对应应用）」+ 证据等级 + 最后修改时间 + 路径；启发式项显示「名称相似，无归属证据，建议保留」；默认未勾选。

## 7. UI 与原型对照

- 原型：`08-apps-list.png`、`09-app-inspector.png`、`10-uninstall-confirm.png`。证据徽标三档：精确（绿）/强（中性）/启发式（橙）；共享项显示「保留」锁图标 checkbox disabled；未选 D 类默认；底部固定「已选 N 项 · X 移入隔离区（尚未释放空间）」。
- R3 实现新增：官方卸载器按钮、残留子 tab（原型已示意）、来源筛选、运行中提示、共享容器清单。

## 8. 验收（详见 `validation/real-world-acceptance.md`、`negative-controls.md`）

- 在干净测试机上安装可丢弃测试应用（本轮不得卸载真实应用）测试：同名不同 Bundle ID、同开发商多应用、共享 Group Container、运行中、多版本、移动后残留、可恢复偏好文件。
- 负控：名称相似目录绝不能被默认勾选；共享容器绝不能被删除；系统应用/当前 MuxLayer 不可卸载；`/Library` 项被 Blocked 且无提权尝试。

## R0.1 修订：批量卸载、结果与 D9 默认保护（权威补充）

- **D9 默认保护**：深度卸载仅默认勾选 应用本体 + 缓存 + 日志 + HTTPStorages；偏好设置、沙盒容器、Group Containers、用户文档、聊天记录、浏览器 Profile、登录数据、账户信息、数据库、密码/凭据、无法确认归属的关联文件**默认不勾选**；即使用户选择深度卸载也不会自动删除它们。
- **批量卸载**：仅 `batchEligible`（非系统/非自身/非受保护/未运行/非官方卸载）应用可勾选；批量计划对每个应用使用深度默认集合（本体+缓存+日志+HTTP），不包含个人数据；共享 Group Container 不清理、多个应用不会重复清理/重复统计同一共享项（检测到共享组时计划提示）；运行中/受保护/需官方卸载的应用跳过并展示数量；单项失败/部分完成如实展示；批量计划弹窗按应用展开具体清单与合计。
- **卸载结果必须区分**：应用本体已移除（隔离区，未释放）；关联文件已清理；已移入隔离区/废纸篓（未释放）；仍有后台组件/登录项；官方卸载流程尚未完成（删除 Bundle 不代表驱动/系统扩展已卸载）；用户个人数据保留；受保护文件跳过；需要额外授权（管理员权限项跳过）；失败/部分完成项保持原样。不得仅因 App Bundle 被移除就宣称所有关联功能已卸载完成。
- **模式切换一致性**：切换 普通/深度/自定义 必须同步更新勾选、数量、金额与风险提示；不允许只改变按钮外观；取消应用本体后按钮/标题/历史均为「清理相关文件」，而非卸载。
- **List 原型**：R0.1 完整产品原型覆盖 14 个示意应用（普通/Electron/App Store/Homebrew/运行中/官方卸载/共享数据/凭据受保护/系统/当前应用）+ 2 组已卸载残留；应用列表、详情、深度、共享保护、批量计划、结果与历史均经真实浏览器验收（`docs/dev/cleanup-center-r0-1/`）。
- 阶段：**R3**（不前置到 R1）；R1 实施原型不展示应用卸载入口（D10）。
