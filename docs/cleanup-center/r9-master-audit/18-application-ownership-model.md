# 18 应用文件归属模型（跨平台）

## 1. 目标

回答“这个文件/目录属于哪个应用、能否安全随该应用处理”，且**不确定时保护或要求人工判断**。禁止仅凭厂商名、路径包含应用名、名称相似度认定归属（需求 13.3）。

## 2. 归属分类

```text
ConfirmedExclusive   可由安装记录/独占声明证明只属于该应用（可推荐随卸载处理）
ConfirmedShared      明确被多个应用/系统组件共享（只能展示；删除需专门确认/禁止）
Probable             有强证据但缺最后一步确认（默认不选，人工确认）
Unknown              证据不足（保护/只读）
Protected            用户数据/凭证/系统组件/共享运行库（禁止普通卸载清理）
```

每条归属必须带：`evidence[]`（类型、来源、时间、置信度）、`owners[]`（应用身份列表）、`state`（已安装/已移动/卷离线/其他用户/便携/已卸载/未知）、`recoverability`、`platform`。

## 3. 证据来源（按平台）

### macOS
| 证据 | 典型数据 | 能证明什么 |
|---|---|---|
| Bundle Identifier | `Info.plist CFBundleIdentifier` | 目录名精确等于 bundle id 的 `~/Library/{Caches,Preferences,Logs,...}` 强证据（ConfirmedExclusive 候选） |
| Team Identifier + 签名 | `codesign -dv` / SecStaticCode | 同一 Team 的多个应用可能共享文件；仅 Team 相同不能证明独占 → 关联到共享分析 |
| Entitlements | App Groups (`com.apple.security.application-groups`), Keychain access groups | Group Container 仅当该 group 只有该应用声明时可独占；多个应用声明 → ConfirmedShared |
| Container metadata | `.com.apple.containermanagerd.metadata.plist` (`MCMMetadataIdentifier`) | 容器归属 bundle id |
| 安装记录 | `.pkg` receipt (`pkgutil --files` 只读列出路径) | 安装器安装的具体路径清单，可证明文件由该包创建；升级/多包需合并 |
| MAS receipt | `_MASReceipt/receipt` | 应用来自 App Store，与官方卸载流程相关 |
| Homebrew Cask/Caskroom | `Caskroom/<token>` + `brew list --cask --zap` 元数据（只读解析本地 Cask 定义） | zap 路径是官方推荐清理清单，需按路径校验是否仍被其他应用引用 |
| LaunchAgent/Daemon plist | `Program`/`ProgramArguments` 指向 bundle 内 | 启动项归属；`/Library` 级只读，如需移除需授权 |
| 运行状态 | NSWorkspace / 进程 cwd / open files | 正在运行/使用中 → 阻断或强提示 |
| 应用数据语义 | 目录结构/扩展名/已知 schema | `Application Support` 可能含用户数据 → Protected（除缓存子目录） |
| 其他已安装应用 | 全量应用清单 | 如果另一已安装应用的 bundle id/entitlement/receipt 也声明该路径 → ConfirmedShared |
| 最近使用/移动标记 | Spotlight/LaunchServices/Finder alias | 判断应用是否已移动/在其他卷 |

### Windows
| 证据 | 典型数据 | 能证明什么 |
|---|---|---|
| Uninstall 注册表 | HKLM/HKCU `SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall` + Wow6432Node：DisplayName/Publisher/DisplayVersion/InstallLocation/UninstallString/QuietUninstallString/EstimatedSize/SystemComponent/ParentKeyName | 已安装应用身份、安装位置、官方卸载入口；SystemComponent/ParentKeyName 可识别组件/补丁，不应独立展示为可卸载应用 |
| MSI 产品 | ProductCode/UpgradeCode、`MsiEnumProducts`/`MsiGetProductInfo`（只读） | MSI 安装身份与官方 `msiexec /x` 卸载 |
| AppX/MSIX/Store | PackageFamilyName、PackageFullName、InstallLocation、PublisherId | Store/MSIX 应用身份与路径 |
| 安装目录 | Program Files/Program Files (x86)/ProgramData/LocalAppData/Roaming/LocalLow 下与 InstallLocation/产品名匹配且**无其他应用引用** | 只能作 Probable；需结合卸载后快照与共享引用 |
| 服务/计划任务/启动项 | Service name/ImagePath、Task path/Actions、Run keys/StartupApproved | 归属与运行状态；默认不应删除，官方卸载器应自行处理 |
| 文件关联/COM/App Paths | ProgID、CLSID、`App Paths\<exe>` | 安装痕迹证据（共享 COM 组件多为 ConfirmedShared/Protected） |
| 卸载前后快照 | 卸载前/后目录、注册表、服务、任务差异 | 判断残留（BCU 置信度模型）：只把“卸载前存在且卸载后仍存在 + 无其他应用引用 + 非用户数据”标残留 |
| 文件系统身份 | FileId + VolumeSerial、Reparse tag、AllocationSize | 空间去重、junction/symlink 防跟随、云占位保护 |
| 其他已安装应用 | 完整应用清单 + 共享组件注册 | 任何其他应用 InstallLocation/服务/启动项/COM 引用 → ConfirmedShared |
| 用户数据语义 | Documents、Pictures、桌面、聊天记录/数据库（如微信/QQ/企业微信的 AppData 数据目录） | Protected；不允许当缓存 |

## 4. 判定算法（建议）

1. **系统/保护优先**：命中系统路径、Windows 组件/WindowsApps/System32/WinSxS、用户凭证/密钥、聊天/文档语义 → 直接 `Protected`，不进入归属推理。
2. **精确身份匹配**（ConfirmedExclusive 候选）：
   - macOS：bundle id 精确目录名、容器 metadata、独占 App Group（检查所有已安装应用声明）、pkg receipt 路径（且无其他包声明）；
   - Windows：MSI product component 文件清单（如可获取）、AppX manifest、卸载注册表 InstallLocation 子树且无其他应用 InstallLocation 嵌套/引用。
3. **共享检测**：对候选路径检查所有其他已安装应用的声明（bundle id、entitlement、receipt、InstallLocation、服务、启动项、App Paths、COM）；存在共享 → `ConfirmedShared`；同厂商其他应用但无直接证据 → `Probable` 或 `Unknown`（**不得**因“腾讯/字节”等厂商名相同自动独占）。
4. **安装状态判定**：应用清单来源完整且确认不存在 → `confirmed_uninstalled`；应用清单不完整/卷未挂载/其他用户 → `Unknown/volume_unmounted`；便携应用 → `Probable` + 用户确认。
5. **残留确认**：需“安装记录存在 + 当前未安装 + 路径证据链接到该应用 + 无其他引用 + 非用户数据”；否则只展示为疑似残留。
6. **执行约束**：ConfirmedExclusive/Probable 默认不选或需确认；ConfirmedShared/Unknown/Protected 不可选；官方卸载器优先；隔离区/回滚必须可用。

## 5. MuxLayer 当前映射与差距

- 已有：bundle id 目录精确匹配（L1/L2/L3）、容器 metadata、独占 App Group、LaunchAgent program、`.env`/密钥保护、系统级只读、隔离恢复。
- 差距：无 Team/多应用共享交叉检查（仅 App Group 独占）、无 pkg receipt 文件清单、无卸载前后对比、无 Windows 任何来源、无应用状态细分（离线卷/其他用户/移动/便携）、无厂商同源多应用共享模型。
- 建议把归属模型落到核心 crate 的 `AppOwnership` 模块，平台提供 `AppInventoryProvider`（macOS Bundles/Receipts/Launchd；Windows Registry/Msi/Appx/Services），规则只消费归属结果，不自行猜路径。
