# 17 软件卸载完整性审计

## 1. 当前 MuxLayer 实现（macOS）

- 发现（`app.rs:767-1108`）：扫描 `~/Applications`、`/Applications`（+ 可选 extra dirs、system）；只识别 `.app` bundle 目录；跳过符号链接应用（本轮实测 1 个：`/Applications/Utilities/Feedback Assistant.app`）。
- 元数据：`Info.plist`（XML + binary bplist00 自实现，`plist_min.rs`）、`codesign` 签名/Team ID（可关闭，本轮关闭）、MAS receipt、Homebrew Caskroom、`pkgutil --pkgs` receipts、bundle 结构（Library/LaunchDaemons、PrivilegedHelperTools、SystemExtensions、Extensions、LoginItems、PlugIns、Frameworks 等仅作为“是否有官方卸载器/不完整包”的证据，不做归属扫描）。
- 关联文件（`scan_associations`，`app.rs:1391-1650`）：`~/Library/{Caches,Logs,HTTPStorages,WebKit,Application Support,Application Scripts,Containers}` 精确 bundle-id 目录名、Container metadata plist、Group Containers（仅独占 entitlement 声明）、LaunchAgents（Program 路径落在 bundle 内）、Preferences/ByHost（仅相关）、Saved Application State；证据等级 L1 exact / L2 strong label / L3 heuristic / shared / protected。
- 残留（`scan_leftovers`，`app.rs:1987-2180`）：未安装 bundle id 的上述目录、LaunchAgents、`/Library/LaunchAgents`（系统级只读）、`/Library/LaunchDaemons`（只读）；最多 500 项；仅人工可选中（`smart.leftovers` 手动、逐项确认）。
- 卸载执行（`apps_api.rs`）：将 bundle 与用户勾选的关联文件分别生成隔离区/文件计划（`app.uninstall.bundle.v1` 等），**不调用任何官方卸载器/脚本**；`official_uninstall=true` 的 App Store 应用 `uninstallable=false`/`batchEligible=false`（只能提示用户通过系统方式处理），本轮实测 Amphetamine（MAS receipt）即如此。没有 `pkgutil --forget`/LaunchServices 清理/卸载前后差异验证/钥匙串项处理。
- 实测（真实 HOME，只读）：发现 **78** 个应用（3.47 s，codesign 关闭）；来源分布以 `unknown` 为主、部分 `app_store`（MAS receipt 存在）；1 个 symlink 跳过；2 个 system LaunchAgent/Daemon plist 解析失败并写 warnings（Oracle Java Updater/Helper-Tool）；残留扫描 **381 项**（1.19 s），证据以 `exact_bundle_id` 和 `container_metadata` 为主，多数 `selectable=true`（可恢复隔离）。

## 2. 与 Mole / Pearcleaner / BCU 对比

| 能力 | MuxLayer | Mole | Pearcleaner | BCU (Windows) |
|---|---|---|---|---|
| 应用发现 | `/Applications`、`~/Applications` bundle；Info.plist/receipt/Cask | macOS `/Applications` + 名称/plist 等多来源、CLI 提示 `mo uninstall` | macOS bundle + Spotlight 辅助 | 注册表 HKLM/HKCU 32/64、MSI、Store/AppX、Steam、Choco、Scoop、Windows Feature/Update、Directory、Preset |
| 关联/残留证据 | 精确 bundle-id 目录、容器 metadata、独占 App Group entitlement、LaunchAgent Program、名称相似 L3 | 名称/bundle id/进程/路径 + 大量规则与保护脚本 | bundle id、team id、entitlements、vendor 目录、名称包含（strict/enhanced/deep） | 卸载前后快照、残留置信度评分（是否仍有同 publisher/名称的应用、是否含 exe、深度衰减、目录名可疑度） |
| 用户数据边界 | 无“应用数据 vs 缓存”语义；关联目录可人工选中（隔离可恢复） | 有活跃进程/项目与手工修改保护 | 可扫描用户 Documents/Desktop/usr/local/private/tmp（风险更高） | 残留仅基于安装痕迹与置信度，不直接等同用户数据 |
| 官方卸载器 | 不调用；仅标记 | `mo uninstall` 有自己的卸载流程（脚本） | Homebrew uninstall / pkg / 直接文件移除；提升权限 Authorization | 执行 UninstallString/QuietUninstallString，MsiExec 专用，支持模拟与重试 |
| 权限/系统组件 | LaunchDaemons/system 只读，不提升权限 | 部分需 sudo（未验证） | 可请求管理员密码 | 可管理员执行 MSI/NSIS 等 |
| 恢复 | 隔离区可恢复（non-overwrite） | 部分 Trash/未验证 | 系统 Trash + Undo | 无自有隔离（依赖卸载器/回收站？） |
| Windows | 无 | 主分支无（windows 独立分支，本轮未获取） | 无 | 完整 |

## 3. 缺口与风险

1. **Windows 完全缺失**：注册表 Uninstall 三视图（HKLM/HKCU/Wow6432Node）、MSI product code、Store/AppX/MSIX、Program Files/ProgramData/LocalAppData 归属、Windows Services/计划任务/启动项、MSI/EXE 官方卸载器、卸载后残留识别——无一行实现。
2. **官方卸载器未执行**：有卸载器的应用（如 App Store、带 helper/pkg 的应用）仍只能把 bundle/关联文件移入隔离区，容易留下 LaunchDaemons、PrivilegedHelperTools、系统扩展、receipt、Keychain、Group Containers 共享数据；同时 App Store 应用 `uninstallable=false` 让用户无法在 MuxLayer 中完成卸载。
3. **归属边界不完整**：
   - Group Containers 仅当 entitlements 独占声明才关联；同厂商多应用（腾讯会议/企业微信/QQ/微信等）共享 Group Container、Vendor 目录、helper 时，可能漏报共享数据或误认独占；
   - 无 Team ID/签名主体的跨应用共享判定（只有单应用 entitlement）；
   - 不检查“其他已安装应用”是否仍引用同一目录/LaunchAgent/helper；
   - 无 Portable/外置/其他用户安装识别；
   - 390+ 个残留项可人工选中，但证据多为 `exact_bundle_id`（目录名等于 bundle id）并非完整安装记录证明；若应用被移至其他卷、其他用户安装、或 bundle 暂不可访问，`app_not_found` 会把这些数据标成残留（说明中有提示但选择开关仍为 true）。
4. **误删风险**：当前关联/残留删除全部走隔离区且不默认选中，风险低于 Pearcleaner deep 模式；但“未安装即残留”的假设在应用位于未挂载外置卷时会产生误报；需要“最近卸载/安装记录/用户已确认”证据或要求逐项确认并显示“可能应用在未挂载卷”。
5. **共享组件边界**：MuxLayer 对 `/Library` 系统级与 LaunchDaemons 只读；但用户级 `/Library/Application Support/<Vendor>`（非 bundle id）不被识别；厂商共享目录既可能漏（不清理）也可能若规则扩展后误判。
6. **卸载后残留验证**：无卸载前/后快照差分（BCU 的做法），因此无法证明“卸载完整”。

## 4. 建议（结合 18 号所有权模型）

- macOS：接入 pkgutil receipt 文件清单（`pkgutil --files` 只读）、Homebrew Cask zap 清单、System Extensions/PrivilegedHelperTools/LoginItems 只读归属；官方卸载器按白名单交互执行（用户显式确认、每类签名/路径验证、记录退出码与前后差异），失败不自动扩展删除。
- Windows：实现 Registry/Uninstall 三视图 + MSI product code + AppX + Services/Tasks/Startup 清单；卸载优先官方卸载器；残留建立“置信度 + 共享引用”模型，不默认删除。
- 残留状态不要简单二元 `installed/uninstalled`：引入 `app_moved / volume_unmounted / other_user / portable / upgrade_leftover / user_kept_data / unknown`，默认仅 `confirmed_uninstalled + exclusive` 可推荐。
- 本轮未在真实用户环境卸载任何软件（遵守边界），全部为只读发现/预览；卸载/恢复/残留清理的破坏性验证需在隔离 Windows/macOS 测试应用仓库完成。
