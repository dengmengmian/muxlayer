# 28 Windows 原生验证（当前 BLOCKED）

## 1. 当前状态

**WINDOWS_NATIVE_RUNTIME = BLOCKED**

- 当前环境为 macOS 26.6.2 / Apple M3；无 Windows 真机、无 qemu/VM 应用、无远程 Windows runner（检查记录）。
- 已完成且可复验：
  - `cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc` → 失败 15 errors（记录于 07/25 R9-001）；
  - `scripts/cleanup-engine-audit/windows-native-scanner` → `cargo check --target x86_64-pc-windows-msvc --offline` **通过**（标准库 + raw Win32 FFI；`FileIdBothDirectoryInfo` 结构偏移编译期 assert）；
  - `scripts/cleanup-engine-audit/windows/acceptance.ps1` 已准备，但**未在 Windows 执行**。
- 未执行 = 未验证。不得把交叉编译、macOS PoC、合成数据当作 Windows 真机通过。

## 2. 真机执行步骤（拿到 Windows 10/11 机器后）

### 2.1 环境记录
- Windows 版本/build、CPU/内存、磁盘类型（NVMe/SATA/外接）、文件系统（NTFS/ReFS/exFAT/FAT32）、卷容量/可用、是否管理员、Rust stable 版本、代理/杀软状态、后台负载。
- 构建：
  ```powershell
  cd scripts\cleanup-engine-audit\windows-native-scanner
  cargo build --release
  ```
- 记录 commit SHA：`git rev-parse HEAD`。

### 2.2 运行验收脚本（只读、普通用户）
```powershell
cd scripts\cleanup-engine-audit\windows
powershell -ExecutionPolicy Bypass -File .\acceptance.ps1 `
  -PocPath ..\windows-native-scanner\target\release\windows-native-scanner-poc.exe `
  -OutputDir ..\..\..\r9-win-results
```
脚本行为：
1. 采集 OS/CPU/内存/管理员状态；
2. 在 `%TEMP%\muxlayer-r9-win-fixture` 创建 1,000 个小文件（20 目录×50）、1 个硬链接、1 个 64 MiB 稀疏文件（`fsutil sparse`）、尝试 1 个符号链接；
3. 运行 `scan <fixture> 4`，解析 JSON：
   - `files >= 1000`；`allocatedBytes > 0`；`logicalBytes > 0`；`wallMs >= 0`；`errors <= 5`；
4. 运行 `usn <drive>`：
   - 管理员：期望 `ok=true`（NTFS；若卷不支持/权限拒绝需记录错误码）；
   - 普通用户：期望 `ok=false`（结构化错误，不崩溃/不静默成功）；
5. 可选 `-FullVolumeRoot C:\Users` 只读整卷/用户卷扫描（不要把 Windows/系统目录作为默认）；检查 `dirs > 0`；
6. 输出 `acceptance-result.json`，任一检查失败退出码 1。

### 2.3 额外人工验证（必须补充，PoC/脚本未覆盖）
| 项目 | 方法 | 期望/通过标准 |
|---|---|---|
| 硬链接去重 | `fsutil hardlink create` 建 A/B，独立副本 C = 相同内容 | 真机需先完成 PoC 的全局 FileId 去重（当前 PoC 未做，仅统计 fileIdsSeen）；验收时必须对账 A/B 只计一次分配空间；C 计入 dupes |
| 稀疏/压缩 | `fsutil sparse setflag/setrange`；`compact /c` 压缩文件 | `AllocationSize`/`GetCompressedFileSize` 与 `fsutil file queryallocatedranges`/Explorer 对账；不得用逻辑大小 |
| Reparse/Junction | `mklink /J`、`mklink /D`、`mklink /H` | 不跟随；不重复遍历；不越界删除目标 |
| 长路径 | >260 字符中文/emoji 路径 | 使用 `\\?\` 正常枚举/读取属性；不崩溃 |
| 权限不足 | 受限 ACL 目录 | 计 error + partial；不静默空目录；不尝试提权 |
| 云占位符 | OneDrive 按需文件（如可用） | 识别 OFFLINE/RECALL_ON_DATA_ACCESS/cloud tag；不触发下载 |
| 非 NTFS | exFAT/ReFS/FAT32 外接卷 | 降级兼容模式；FileId/去重 unsupported 明确；USN 不调用 |
| MFT/USN | 管理员运行 usn 子命令 | 记录 records/iterations；Journal ID/NextUsn/LowestValidUsn 变化处理测试；只读 |
| 卷重挂/离线 | 外接盘断开重连/盘符变化 | 索引 cursor 失效回退全量；VolumeGUID 识别；不误删 |

### 2.4 PoC 已知限制（在执行前/报告中必须注明）
- Windows PoC 仅实现 `GetFileInformationByHandleEx(FileIdBothDirectoryInfo)` 批量枚举 + reparse 不跟随；**未实现全局 FileId 硬链接去重**（`hardlinkDupes` 固定 0，仅输出 `fileIdsSeen`）；`usn` 只统计 USN_RECORD_V2 数量，不建立父子树/不读分配大小；未实际读取 `GetCompressedFileSizeW`；无分配空间/压缩/稀疏真机对账数据。
- 因此当前 PoC 只能证明接口/编译/枚举骨架可行性；Win 原生验收 PASS 需要补齐上述检查或由后续正式实现替代。

## 3. 通过标准与门禁

- Windows 原生验证 PASS 必须同时满足：
  1. `acceptance.ps1` 全检查通过 + 2.3 人工验证表全部有记录证据 + 2.2 夹具扫描结果与 PowerShell/官方工具对账（分配/逻辑/文件数/硬链接/稀疏/压缩）+ 3. 非 NTFS/权限/长路径降级通过 + 4. USN 管理员/普通用户行为正确。
- 在真机执行前，任何文档/报告中的 Windows 结论只能写：源码审计 / 编译检查 / PoC 编译通过 / API 调研；运行状态为 **BLOCKED**，不得写“已支持 Windows”。

## 4. 当前已存在但未执行的门禁

`WINDOWS_NATIVE_BENCHMARK = NOT_EXECUTED`（见 30）；`WINDOWS_SCANNER_AUDIT = PASS`（源码/API/编译层面完成，含运行时限制披露）；`WINDOWS_NATIVE_RUNTIME = BLOCKED`。
