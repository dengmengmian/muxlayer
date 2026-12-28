# macOS 系统集成与权限（macOS Integration）

> 依据：`validation/feasibility-results.md` V4（本机只读探测，macOS 27.3.1 arm64）、`architecture/existing-muxlayer-audit.md`（打包/部署现状）、Apple 官方机制（标注 DOCUMENTED，未在本轮网络核对的标 UNKNOWN）。本机探测均为 `RUNTIME_VERIFIED`（只读，未触发 TCC 授权）。

## 1. 现状与约束（MuxLayer）

| 事实 | 证据 |
| --- | --- |
| 主应用未启用 App Sandbox（无 entitlements 模板） | `packaging/macos/` 仅网络扩展有 entitlement；`scripts/build-macos-candidate.sh` 用 hardened runtime + notarization（`scripts/build-macos-candidate.sh:468,471`） |
| 主窗口 Tauri capability = `core:default` + opener/updater/process/clipboard/autostart；**无 fs/dialog/notification 权限** | `src-tauri/capabilities/default.json` |
| Info.plist 只有 URL scheme `muxlayer://`；无 usage description | `src-tauri/Info.plist` |
| 现有 macOS 原生依赖：`objc2` 0.6、`objc2-foundation` 0.3、`objc2-app-kit` 0.3（当前 features: NSPasteboard/NSImage/NSBitmapImageRep/NSWindow/NSPanel）、`core-foundation` 0.10、`libc` | `src-tauri/Cargo.toml` |
| 打包：DMG/NSIS/MSI/AppImage/deb targets；macOS 发布脚本已 notarize | `src-tauri/tauri.conf.json`、`scripts/release-macos.sh` |

**结论**：Cleanup Center **不新增 entitlement、不修改 Info.plist、不新增 Tauri 插件 capability**；以普通用户权限运行在现有 hardened runtime 签名下。使用已有 `objc2-*` 依赖（只需在 `src-tauri/Cargo.toml` 为 macOS target 增加 `objc2-app-kit` 的少量 features：`NSWorkspace`、`NSRunningApplication`、`NSOpenPanel` 等，属于现有依赖 feature 开关，不新增 crate）。

## 2. 逐项系统能力评估

| 能力 | 是否需要 | 公开 API / 方式 | 最低系统版本 | 权限要求 | 签名要求 | 拒绝/不可用表现 | 对打包/其他模块影响 | 第一版 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 应用元数据（Bundle ID/版本/名称/可执行文件） | 是（R2） | 直接读取 `Contents/Info.plist`（`plist` crate，纯 Rust） | — | 无（文件可读即可） | 无 | 解析失败 → 该应用标记 Unknown，不进入卸载列表（或只读展示无 Bundle ID） | 无 | R2 |
| 代码签名 / Team ID / entitlements | 是（R2，归属证据） | `/usr/bin/codesign -d --entitlements :- --xml <app>` / `codesign -dv --verbose=4`（子进程，参数数组）；V4 已确认 `codesign -dv` 可读 Identifier/TeamIdentifier/flags | macOS 10.x+（codesign 系统自带） | 无 | 无 | 失败/超时（2s）→ 该项证据缺失，不默认勾选 | 无 | R2 |
| 运行中应用检测 | 是（R2，缓存/卸载保护） | `lsappinfo list`（V4 可读，人读文本需容错）或 `NSRunningApplication.runningApplications(withBundleIdentifier:)`（objc2-app-kit） | 10.6+（NSRunningApplication） | 无 | 无 | 获取失败 → 视为「运行状态未知」→ 缓存/卸载项不默认、Blocked 提示 | 需在 `src-tauri` 的 macOS target 增加 objc2-app-kit features | R2（R1 无应用卸载） |
| 容器元数据 | 是（R2） | 读 `~/Library/Containers/<id>/.com.apple.containermanagerd.metadata.plist` 的 `MCMMetadataIdentifier`（Pearcleaner 同法） | — | 普通用户可读（V4 仅确认目录元数据可读，**内容读取未实测** `UNKNOWN`） | 无 | 不可读 → 无证据，不默认 | 无 | R2 |
| LaunchAgent / LaunchDaemon 识别 | 是（R2 只读；写操作不做） | 读 `~/Library/LaunchAgents/*.plist`（`plist` crate），解析 `Label`、`Program`/`ProgramArguments`；只做只读证据匹配 | — | 用户目录可读（V4 确认元数据权限）；`/Library/LaunchDaemons` 可读但**不写** | 无 | 不可读/解析失败 → Unknown | 无 | R2 |
| 官方卸载器识别 | 是（R2 引导） | 检查 app 内 `Contents/Helpers`/`Resources` 常见卸载器名称、`Info.plist` 自定义键？(需谨慎，不误认二进制)；只引导用户自行打开/运行 | — | 无 | 无 | 无识别 → 显示「未发现官方卸载器」 | 无 | R2 |
| 目录选择 | 是（R1 配置开发根） | `NSOpenPanel`（objc2-app-kit，`canChooseDirectories=true`、`allowsMultipleSelection`）或自研最小 Tauri 命令；非沙盒应用无需 security-scoped bookmark | 10.6+ | 无 | 无 | 取消 → None | 新增 feature 开关，无插件权限 | R1 |
| 在 Finder 显示 | 是 | `NSWorkspace.activateFileViewerSelectingURLs` 或 `open -R <path>`（Tauri opener 已有 `opener:default`，可 `revealItemInDir` 但仅限 scope？） | 10.6+ | 无 | 无 | 失败 toast | 无 | R1/R2 |
| 完全磁盘访问（FDA） | 可选（用户自行开启） | 无 API 主动申请；用户手动在 系统设置 › 隐私与安全性 › 完全磁盘访问权限 添加 MuxLayer；可 `open "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"` 引导（深链行为未实测 `UNKNOWN`） | 10.14+ | 用户手动授权；**TCC 权限绑定应用签名/bundle id**：开发期 ad-hoc 重新构建可能需重新授权（`INFERRED`） | 需稳定签名（发布版 Developer ID 签名 + notarize） | 未授权时 TCC 保护目录读取返回 `EPERM`（部分目录会弹出系统「允许访问」提示，依位置而定）；扫描记录 `permission_denied` → `incomplete=true` + 权限说明 UI | 不修改打包 | 不默认申请；R1 只展示错误聚合 + 说明页 |
| Files and Folders（TCC） | 自动触发 | 访问 `~/Desktop`、`~/Documents`、`~/Downloads` 时系统可能弹一次「MuxLayer 想访问…」；由系统决定 | 10.15+ | 用户点允许/拒绝 | 稳定签名 | 拒绝 → 该根 `permission_denied`；R1 大文件扫描这些目录仅当用户选择/授权 | 无 | 按需（用户选根） |
| 废纸篓 | R2+ 可选 | `FileManager.trashItem(at:resultingItemURL:)`（NSFileManager，objc2-foundation） | 10.8+ | 普通用户；仅目标文件可访问 | 无 | 失败 → Blocked，不 fallback 到永久删除；R1 不调用（用隔离区） | 无 | R2+ |
| 卷信息 / 可用空间 | 是（R1） | `statvfs`（libc，V3 实测 `f_frsize=4096`）；挂载表 `getmntinfo`（libc）或 `diskutil`（仅调试用非运行时依赖） | — | 无 | 无 | 失败 → volume_delta 置空、估算不依赖 statfs | 无 | R1（statvfs）；挂载表 R1 可简化为 dev 匹配 |
| APFS clone-id | 否（R2 增强） | `getattrlist()` 扩展 fork 属性 `ATTR_CMNEXT_CLONEID(0x100)` + `ATTR_CMNEXT_EXT_FLAGS(0x200)` / `EF_SHARES_ALL_BLOCKS(0x40)`（Mole `clone_darwin.go:19-55` 源码；需 unsafe FFI + `FSOPT_NOFOLLOW|FSOPT_ATTR_CMN_EXTENDED`；`getattrlistbulk` 可批量） | 需验证（Mole clone_test；`ATTR_CMNEXT_CLONEID` 可用系统版本 `UNKNOWN`） | 无 | 无 | 失败 → `None` 回退保守估算（`clone_uncertain=true`） | 需 `src-tauri` macOS 适配层 unsafe/lifc（允许；根 workspace crate 不允许） | R2（先写实测测试再启用） |
| App 沙盒 / Security-scoped Bookmark | **不需要** | 非沙盒应用直接用 POSIX 路径；书签仅沙盒需要 | — | — | — | — | 不启用 Sandbox | 不采用 |
| Spotlight `mdls`/`mdfind` | 可选（最近使用时间补充；应用发现不依赖） | `mdls -name kMDItemLastUsedDate`（V4 可读）；Spotlight 关闭 → 字段为空 | — | 无 | 无 | 为空 → 显示「未知」，不伪造 | 无 | R2（可选，失败降级） |
| LaunchServices | 间接（`open`/Finder 显示；应用发现用目录扫描即可） | 不调用私有 `_LSCopyAllApplicationURLs`（Lemon 私有符号风险） | — | — | — | — | — | 不采用私有 API |
| FSEvents | **不需要**（R1–R2） | `notify` crate 或 FSEvents API 仅 R5 重新评估 | — | — | — | — | — | DEFER |
| Service Management（`SMAppService`）/ 登录项管理 | R6（仅只读展示 + 引导系统设置） | `SMAppService`（13.0+）；`sfltool dumpbtm` 需权限（未验证）；不通过删 plist 模拟禁用 | macOS 13+ | 用户需在系统设置确认 | — | 无法管理 → 只读展示并引导 | 不新增 helper | DEFER（R6） |
| XPC / 特权 Helper (SMAppService.daemon / LaunchDaemon) | **不需要** | — | — | root 安装（禁止） | — | — | 不引入 | 不采用（R1–R6） |
| System Extension / Network Extension | **不需要**（网络扩展属 Network Center，与本专项无关） | — | — | — | — | — | 不改现有网络扩展 | 不采用 |
| Hardened Runtime / Notarization | 已有 | 现有 `scripts/release-macos.sh`/`build-macos-candidate.sh`；不新增 entitlement | — | — | Developer ID Application + notarize | — | 保持现状 | 复用 |
| 终止/停止应用（卸载前） | R2 仅提示用户退出，不自动 `terminate`（避免丢未保存数据） | 检测运行中 → 提示用户退出；不调用 `NSRunningApplication.terminate`（对比 Pearcleaner 自动 terminate） | — | — | — | 运行中 → Blocked/提示 | 无 | R2 |

## 3. 权限边界（硬规则）

1. **GUI 永不以 root 运行**；不调用 `osascript ... with administrator privileges`、不调用 `sudo`、不调用 `AuthorizationExecuteWithPrivileges`（已废弃，Lemon 教训）、不安装 Helper/Daemon。
2. **不默认申请完全磁盘访问权限**：不在首次启动弹「请开启 FDA」阻塞流程；只在权限不足结果中提供说明入口，由用户自行决定。
3. **不引导关闭 SIP / 系统保护**；不修改系统服务/权限/启动项。
4. 遇到 `/Library/LaunchDaemons`、`/Library/PrivilegedHelperTools`、`/Library/Application Support` 等系统级路径：只读展示 + 标记 `admin_required`，R1–R2 不执行删除，引导官方卸载器或系统设置。
5. **TCC 受限 ≠ 空目录**：`permission_denied` 计数 + 样本入 `ScanErrors`，UI 明示 incomplete 与受影响范围；不得把未扫描目录的大小当 0。
6. 只使用公开/稳定 API；不使用私有 LaunchServices 符号（`_LSCopyAllApplicationURLs`）、不依赖私有框架（PackageKit/CommerceKit）。`getattrlist` 属 syscall 公开接口（需 R2 验证）；`readdir` 类同理。
7. 不为了「扫描更全」而静默提升权限；不把用户拒绝 TCC 的结果说成「已完成扫描」。

## 4. 与打包/分发的关系

- 无新增 entitlements/capability → **不改变现有打包、签名、自动更新链路**。
- 新增 macOS target 依赖 only feature flags of existing `objc2-app-kit`（及 `objc2-foundation` 可能 `NSFileManager`、`NSURL` features）→ 二进制略增；需在候选构建后复核 `scripts/test-macos-candidate.sh`/notarization（R1 门禁）。
- `src-tauri/Cargo.toml` 的 `[target.'cfg(target_os = "macos")'.dependencies]` 增加 `muxlayer-cleanup` path 依赖（跨平台 crate），并在 `objc2-app-kit` features 里按需增加 `NSWorkspace`、`NSRunningApplication`、`NSOpenPanel`（以实际 API 为准，R1 任务验证编译）。
- 开发构建若使用 ad-hoc 签名，FDA 授权可能随重建失效（`INFERRED`，未实测）；文档提示使用稳定签名的候选构建做权限验收。

## 5. 未验证的假设（`UNKNOWN`，进入 R2/R3 实测清单）

1. `nsopenpanel`/NSWorkspace 在 objc2 0.3 中的具体 API 名称与 feature 门控（编译时确认）。
2. 读取 `~/Library/Containers/<id>/.com.apple.containermanagerd.metadata.plist` 在本机当前 macOS 是否无需 FDA（V4 未实际读取）。
3. `getattrlist` `ATTR_CMNEXT_CLONEID`/`EF_SHARES_ALL_BLOCKS` 在 macOS 27.3 的实际行为与最低版本（Mole 有测试但本轮未运行）。
4. `trashItem` 在无权限/外置卷下的失败模式。
5. `open "x-apple.systempreferences:..."` 深链在 macOS 27 的可用性。
6. `mdls` 在 Spotlight 禁用时的返回（V4 仅索引开启时验证）。
7. Tauri 主窗口 capability 是否需要为自研 NSOpenPanel 增加任何权限（预期不需要，因非 Tauri dialog plugin）。
8. 非沙盒 + hardened runtime 下 `~/Desktop` 等 TCC 提示的具体触发行为。

## R0.1 macOS 集成补充（权威）

- **普通用户权限优先（D7）**：R1 只扫描用户配置开发根 + 只读 `cargo metadata`/git + 状态目录读写；不请求 root、不安装 Helper、不强制 FDA、不改系统设置/启动项/权限/网络；TCC 保护的目录/不可访问路径按「无法访问/—」展示，不计 0 占用、不计已清理。
- **R1 明确不需要**：NSWorkspace/NSRunningApplication（应用发现属 R3）、容器 metadata、LaunchAgent plist、`getattrlist` clone-id（R5 评估）、废纸篓/跨卷移动（R1 无隔离 UI）、Security-scoped bookmark（非沙盒应用）。
- **按需**：`NSOpenPanel` 目录选择（若采用，最小 objc2 FFI 封装于 platform.rs，主线程要求/异常输入测试）；`realpath`/`lstat`/`flock`/`openat/unlinkat`（rustix，核心安全封装）；`statfs` 可用空间仅作对照。
- **D11**：如后续需要 `getattrlist`/`getattrlistbulk`（clone-id/物理占用）或进度/系统扩展信息，按最小 unsafe 边界 + 安全不变量 + 测试执行；失败/权限不足回退「未知/估算」；R1 不默认引入。
- **权限不足/拒绝/撤销**：继续正常完成可访问部分；受影响目录列在「无法访问」并说明；恢复权限后重新扫描/重新检查（Worktree `.env` 等场景）；不提示用户关闭 SIP/降低系统保护。
- **隐私**：只读元数据（不读文件内容、不读取聊天/凭据/私人文档）；原型全部示意数据不接真实磁盘；正式产品不上传任何路径/清单/证据。
