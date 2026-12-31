# 21 平台能力矩阵

| 能力 | macOS 现状 | macOS 目标 | Windows 现状 | Windows 目标 |
|---|---|---|---|---|
| 批量目录枚举 | 无（walkdir+每项 lstat） | `getattrlistbulk` + 回退 + 有界并行（PoC 已在 HOME 31.8s/2.38M 文件） | 不可编译（15 错） | 标准：`GetFileInformationByHandleEx(FileIdBothDirectoryInfo)`/`FindFirstFileExW`；增强：USN/MFT 可选 |
| 稳定文件身份 | `(dev, ino)` 可用（APFS volume group dev 相同场景需注意） | Volume UUID + `(dev,ino)` | `dev=ino=0`（错误） | VolumeGUID + FileId；non-NTFS 标 weak |
| 硬链接识别/去重 | 单次扫描内按 (dev,ino) | 全局索引级去重（跨模块/重启） | `nlink=1` 恒假 | FileId/VolumeGUID 去重；无 FileId 时 unsupported |
| 分配空间 | `st_blocks*512`（与 du 对齐） | 加 clone/共享/confidence | `len/512`（错误） | `AllocationSize` + `GetCompressedFileSizeW` + sparse/compressed |
| APFS clone / NTFS 压缩稀疏 | 未识别（clone_uncertain） | `ATTR_CMNEXT_CLONEID/EXT_FLAGS` 或标注估算 | 无 | 属性标志 + AllocationSize/压缩大小 |
| 持久变更日志 | 无 | FSEvents per-volume + 持久 eventId + drop 标志处理 | 无 | USN Journal（JournalID/NextUsn/LowestValidUsn）+ ReadDirectoryChangesW 仅进程内补充 |
| 索引持久化 | 仅展示快照 JSON | SQLite 文件/目录/聚合/代际 | 同左 | 同左（含卷 GUID） |
| 增量恢复 | 内存 mtime 局部刷新，≥256 KiB 才记录 | 事件 + 校验 + 回退全量 | 无 | USN + 兼容 mtime 重扫 + journal 失效回退 |
| 原生回收站 | 隔离区 `renameat` 同卷，可恢复 | 保留 + 系统 Trash 可选交互 | 无 | 隔离区 MoveFileExW 同卷 + 可选 Recycle Bin API |
| 隔离/恢复/清除 | fd 相对 + 快照 + NOREPLACE（较成熟） | 保留；clone/hardlink freed 置信度修正 | stub 全部 unsupported | Handle 相对/防 reparse 跟随 + 同卷移动 + 身份复核 + 恢复不覆盖 |
| 官方卸载器 | 不执行（仅标记） | 白名单交互执行 + 前后差异 | 无 | MSI/UninstallString 受控执行 + 权限提示 |
| 应用发现元数据 | Bundle/Info.plist/receipt/codesign/Cask（78 应用实测） | 补 receipt 文件清单/team 共享/Launchd 归属 | 无 | Registry 32/64 + MSI + AppX + Services/Tasks/Startup + 便携 |
| 系统保护路径 | Unix 前缀 + `.git/.ssh/agent/secret`（实测有效） | 保持 + 平台扩展 | 无（遗留 Unix 前缀） | `%SystemRoot%/%ProgramFiles%/%ProgramData%/WinSxS/WindowsApps/注册表/服务` 等 |
| 权限处理 | 记录错误 + partial；Full Disk Access 引导命令 | 保持/细化权限组脱敏 | 无 | ACL 错误分类 + partial；不绕过权限 |
| 启动项 | 只读发现/状态/能力矩阵；不调用 sfltool | 保持只读 + 系统设置深链 | 无 | 服务/任务/启动项只读清单 + 官方通道修改 |
| 分配空间对账 | 与 `du` 误差 0.18%；无 purgeable/snapshot | 加 volume/capacity/purgeable 只读对账 | 无 | 与 `fsutil`/PowerShell/ Explorer 口径对账脚本 |
| 清理执行可用性 | 可用 | 保留 | **不可用/不可编译** | R9.1-R9.5 全链路实现并真机验收 |

## 能力协商建议接口（伪代码）

```rust
trait PlatformCapabilities {
    fn bulk_enumeration(&self) -> Quality;        // Native | Fallback
    fn stable_file_identity(&self) -> Quality;    // Exact | Weak | Unsupported
    fn persistent_change_journal(&self) -> JournalSupport; // FsEvents | Usn | None
    fn clone_detection(&self) -> bool;
    fn reliable_allocation(&self) -> Quality;     // Exact | Estimated | Unsupported
    fn native_trash(&self) -> bool;
    fn official_uninstaller(&self) -> bool;
    fn protected_roots(&self) -> &'static [PathRule];
}
```
所有派生指标必须带上这些能力的质量标记；不支持的路径返回结构化 `Unsupported`，禁止填 0 或逻辑大小伪装。
