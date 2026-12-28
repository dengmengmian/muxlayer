# 应用关联文件归属模型（Application Ownership）

> 依据：`research/pearcleaner.md`（精确证据仅应用路径/容器元数据/entitlements/Steam；其余为名称 contains）、`research/tencent-lemon.md`（信任级/容器 plist/launchd Program）、`validation/feasibility-results.md` V4、`product/application-uninstaller.md`。

## 1. 证据等级定义（写入 `Evidence` 枚举）

| 等级 | 定义 | 可否默认勾选 | 可否批量 | 误判可能 | 删除前必须 |
| --- | --- | --- | --- | --- | --- |
| **L1 精确** | 由系统/应用自身生成的唯一绑定：Bundle ID 精确目录名（reverse-DNS 且来自 Info.plist `CFBundleIdentifier`）、容器元数据 `MCMMetadataIdentifier == bundle_id`、App Group entitlement 且无其他已安装应用声明、LaunchAgent `Program`/`ProgramArguments[0]` 位于该 app bundle 内、pkg 收据 package id == bundle id（且无共享）、应用本体路径 | 仅 A 类（缓存/日志/HTTPStorages/SavedState）；D 类仍需逐项 | 仅 A 类 | 低（目录名精确 + 应用确实存在且 bundle id 匹配）；仍需排除共享 | 身份复核（dev/ino/size/mtime）+ 应用未运行 + 重扫保护 |
| **L2 强** | 容器目录名 == bundle id 但**无元数据可读**（降级）；LaunchAgent `Label` 含 bundle id 前缀；`Application Scripts/<bundle_id>` 目录名精确；`Group Containers` 命名匹配但 entitlement 未取到（不默认） | ❌（需逐项确认） | ❌ | 中（其他应用/版本可能复用同 id 或目录） | 同 L1 + 用户勾选 |
| **L3 启发式** | 应用显示名/公司名/TeamID 出现在目录名或文件名；`Application Support/<App Name>`；`~/Library/Logs/DiagnosticReports/<App>*`；目录名含厂商名 | ❌ 默认不选；逐项；不批量 | ❌ | 高（通用名、同厂商多应用、同名不同应用） | 逐项确认 + 强提示「未找到归属证据，建议保留」 |
| **共享** | Group Container / Application Support 子目录被其他已安装应用（不同 bundle id）的 entitlements/LaunchAgent/容器引用；同一 Bundle ID 多副本应用共享数据 | ❌ 禁止删除 | ❌ | — | 不进入可执行计划；展示原因 |
| **不可判定** | 证据缺失/读取失败（TCC、解析失败、codesign 不可用） | ❌ 不展示为可清理 | ❌ | — | 仅只读或隐藏 |

## 2. 逐条匹配算法（实现要求）

1. **应用身份**：从 Info.plist 读 `CFBundleIdentifier`（必须满足 reverse-DNS 形态；缺失/异常 → 该应用所有关联只可 L2 以下，不可卸载深度）。
2. **L1 候选路径表**（显式、不递归全 Library）：
   ```
   ~/Library/Caches/<bundle_id>
   ~/Library/Logs/<bundle_id>
   ~/Library/HTTPStorages/<bundle_id>
   ~/Library/WebKit/<bundle_id>
   ~/Library/Preferences/<bundle_id>.plist
   ~/Library/Saved Application State/<bundle_id>.savedState
   ~/Library/Application Support/<bundle_id>
   ~/Library/Application Scripts/<bundle_id>
   ~/Library/Containers/<bundle_id>            （→ 读 .com.apple.containermanagerd.metadata.plist 的 MCMMetadataIdentifier 验证；字段不匹配或缺失 → 降级 L2）
   ~/Library/LaunchAgents/                     （逐个 plist 解析：Label/Program/ProgramArguments；Program 在 bundle 内 → L1；否则 Label == bundle_id 或前缀 bundle_id + "." → L2）
   ```
3. **Group Containers**：对已安装应用批量取 entitlements（`codesign -d --entitlements :- --xml`，每个应用一次，缓存到扫描会话；失败 → 该应用 groups 为空并标 Unknown）。若容器 `group.X` 出现在应用 A 的 groups 中：
   - 仅 A（及同 bundle id 副本）声明 → L1 候选（仍 D 类逐项，默认不选）；
   - 任何其他已安装应用也声明 → **共享禁止删除**；
   - 无任何应用声明但名称匹配 bundle_id → L2/L3 需确认。
   - **同一 Team ID 不证明独占**：只用于展示开发者信息/辅助发现（L3 展示用），**禁止**据此删除。
4. **名称相似扫描（L3）限额**：只在 `~/Library/Application Support`、`~/Library/Caches`、`~/Library/Preferences`、`~/Library/Logs` 顶层（不递归深）查找与「应用名/公司名」归一化后相似的条目（≤50 条）；产出 L3（默认不选）；匹配词长度 < 4 字符、通用词（`data`、`app`、`support`、`cache`、`logs`、`com`、`net`、`org`、`Apple`、`Adobe`? 厂商名只 L3 不默认）不单独成项。
5. **pkg 收据**：`pkgutil --pkgs` 列表与 `pkgutil --pkg-info <id>` 读 installment；仅用于来源识别与提示（删除收据需 admin，不自动）。
6. **Homebrew Cask**：检测 Caskroom 记录（`/opt/homebrew/Caskroom/<token>` 或 `/usr/local/Caskroom`）；用于来源标签与「引导 brew uninstall」；不作为关联文件归属证据。
7. **多副本**：同 Bundle ID 在多个路径存在 → 所有关联项标「同 Bundle ID 多副本 → 数据可能共享」→ 卸载任一副本时 D 类关联文件不默认/需确认（即使 L1），本体/缓存仍可。
8. **应用已卸载（残留）**：对没有对应已安装应用的精确路径（bundle_id 格式目录/文件名）→ 标「精确 Bundle ID · 未找到对应应用」；仅 R4 展示（默认不选）；需要额外确认可能来自外置卷未挂载的 app。

## 3. 禁止的证据/推断（写进代码评审检查表）

| 禁止 | 原因 / 教训 |
| --- | --- |
| `path.contains(bundle_id)` 任意子串匹配 | Pearcleaner Strict 也使用 contains；会命中 `com.foo` 与 `com.foobar`、备份路径 |
| 大小写不敏感/归一化后的名称 `contains` 直接当 L1 | 通用词/本地化名称误判 |
| 用 Team ID 或公司名断定文件属于某单一应用 | 同开发商多应用共享；Team ID 只证明签名者 |
| 用「文件名带 Backup」「旧」等推断可删/保留 | 名称不是证据；仅 L3 展示并默认保留 |
| 将 `AppInfo.system` 仅作展示不用于保护（Pearcleaner 缺陷） | MuxLayer 必须把系统应用/当前应用作为 F 类硬保护 |
| 删除 Keychain 条目 | 凭据永不触碰；不调用 `security` 修改 |
| 自动执行应用内脚本/卸载器 | 未知代码执行风险；仅引导用户 |

## 4. 展示与交互约束

- Inspector 分组：应用本体（必选）/ 缓存与日志（L1，A 类深度默认）/ 应用数据与设置（L1，D 类默认不选）/ 共享与待确认（共享锁定 + L3 默认不选 + 个人文档仅显示不勾选）。
- 每行展示：名称、路径（mono）、大小、证据标签（精确 Bundle ID / 容器元数据 / App Group 共享 / LaunchAgent Label / 名称相似）、风险文案（是否含用户数据）。
- 「可确认总占用」= 本体 + L1 项之和？**口径**：演示/原型写「可确认总占用 = 本体 + 已确认关联（L1）」；UI 必须把 L2/L3 与共享分开单列，不混进可确认总占用（避免误导）。
- 卸载确认弹窗逐项列出所选（名称+分组+证据+大小），并明确「未选中的偏好/容器/Support 将保留」「共享容器与名称相似项不会删除」「需要管理员权限的项将被跳过」。

## 5. 测试样例（R3 验收，必须独立测试应用）

| 样例 | 预期 |
| --- | --- |
| 测试 App A（bundle id `test.a`）放在 `~/Library/Caches/test.a`、`Preferences/test.a.plist` | L1；缓存默认选（深度）、偏好不默认 |
| 同名不同 Bundle ID 的 App B（`test.b`） | `test.b` 目录只归 B，A 的扫描不含 `test.b`；名字相似项 L3 |
| 同一开发商两个应用共享 `Group Containers/group.test.shared`（entitlements 都声明） | 共享禁止删除；即使卸载其中一个也不勾选 |
| 仅一个应用声明 `group.test.only` | L1 候选（D 类、默认不选） |
| 容器元数据标识符与目录名不一致（构造/改名） | 不判 L1；降级 L2 需确认 |
| `Application Support/TestApp`（无 bundle id）但应用名 TestApp | L3 默认不选、逐项、标建议保留 |
| 名称含 `cache` 的普通用户目录（如 `~/Library/Application Support/cache-data`） | 不被任何规则命中 |
| 运行中的应用 | 卸载阻止/缓存跳过 |
| 系统应用 Safari | 系统保护，不可卸载 |
| 多副本同 bundle id | 数据项共享标记，不默认 |
| TCC 不可读容器 | 权限错误记录；不假设为空；不展示为可删 |
| 名称相似目录项 | 默认不勾选；无法批量；确认需逐项 |

## R0.1 增补（权威）

- **深度卸载默认保护（D9）**：仅默认勾选 应用本体 + 缓存 + 日志 + HTTPStorages；偏好设置、沙盒容器（Containers）、Group Containers（永远禁止删除）、Application Support/用户数据、登录项、辅助组件、无法确认归属项默认不勾选，需逐项确认；不因用户选择深度模式而自动删除个人数据。
- **证据等级使用**：L1 精确（Bundle ID 约定目录/容器元数据/App Group entitlement 且无其他应用引用/LaunchAgent Program 指向 Bundle/pkg 收据）默认可选（仍需保护策略）；L2 强（如目录名精确但缺元数据）需确认；L3 启发式（名称/厂商名/TeamID）永不默认、逐项确认、不批量、标「默认不选 · 建议保留」；**同一 Team ID 不能证明文件只属于一个应用**，不得作为批量清理依据。
- **共享容器**：跨应用 entitlements 扫描任一其他应用引用 → 禁止删除；多应用共享不重复清理/不重复统计。
- **官方卸载程序应用**：本流程不删除/不移动应用本体（禁用并引导官方流程），仅可逐项清理缓存日志；结果说明删除 Bundle 不代表驱动/系统扩展已卸载。
- **已卸载残留**：精确/启发式均不默认勾选；无法 100% 证明无主（未挂载外置盘、被移动应用/多版本）→ 展示不确定；启发式默认建议保留。
- **原型验收负控**：`APPS-07`–`APPS-11`、`NEG-06`；共享容器不进入批量计划/隔离区；受保护/系统/自身/运行中应用复选框禁用。
