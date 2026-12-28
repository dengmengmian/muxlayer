# 平台抽象与跨平台边界（Platform Abstraction）

> 依据：`validation/feasibility-results.md` V1–V4、`research/mole.md`（macOS `getattrlistbulk`/clone-id）、`architecture/architecture-proposal.md` §3。原则：**核心跨平台，平台能力显式注入；不为未验证平台做过度抽象；第一版仅 macOS 可用。**

## 1. 边界划分

| 层 | 跨平台（`crates/muxlayer-cleanup`，无 `cfg` 业务分支） | 平台专用（经 `PlatformOps` trait，R1 仅 macOS 实现） |
| --- | --- | --- |
| 扫描 | walkdir 遍历、排除、错误分类、取消、进度、collector 聚合 | 卷信息（`statvfs`/挂载表）、clone-id 查询（macOS `getattrlist`，R2） |
| 开发清理 | 项目标记表、Cargo/Node/Go/Python 等生态检测、Cargo metadata/flock 逻辑（Unix flock；Windows 走平台）、Git 命令调用（子进程） | 进程/文件锁的 OS 差异实现（`flock` vs `LockFileEx`） |
| 系统清理 | 规则引擎、路径规范化、保护策略框架、计划/复核/统计/状态机 | 系统目录默认表（`~/Library/Caches` vs `%LOCALAPPDATA%` vs `~/.cache`）、应用发现、运行中应用检测 |
| 应用卸载 | 归属证据模型、风险分级、计划生成 | app 元数据（Info.plist/签名/Team/容器 meta/LaunchAgent）、Trash、官方卸载器识别 |
| Git Worktree | 集成判定三级证据（R0.1：祖先关系=明确已集成；内容等价=疑似仅人工审查；未集成/未知阻止）、状态解析（porcelain `-z`）、安全决策表、移除计划 | `git` 二进制发现与版本检查；无（Git 命令本身跨平台） |
| 执行/恢复 | 状态机、journal(DB)、隔离逻辑（同卷 rename）、报告 | fd 相对删除实现（Unix `rustix`；Windows std+句柄）、Trash、卷可用空间 |
| UI | 数据模型/视图类型/i18n key | 目录选择器（NSOpenPanel）、Finder 打开/定位 |

## 2. `PlatformOps` trait（核心定义；由适配层实现并注入）

```rust
// crates/muxlayer-cleanup/src/platform.rs（仅声明；无平台实现）
pub trait PlatformOps: Send + Sync {
    fn os_name(&self) -> &'static str;                      // "macos" | "windows" | "linux"
    fn volume_info(&self, path: &Path) -> Result<VolumeInfo, PlatformError>;
        // VolumeInfo { id: String, mount_point: PathBuf, fs_type: String, is_local: bool, is_removable: bool, total_bytes: u64, avail_bytes: u64, f_frsize: u64 }
    fn clone_identity(&self, path: &Path) -> Option<CloneIdentity>;   // macOS getattrlist；不支持返回 None（调用方回退估算）
    fn running_bundle_ids(&self) -> Result<Vec<String>, PlatformError>;
    fn is_bundle_running(&self, bundle_id: &str) -> Result<Option<bool>, PlatformError>; // None = 无法判断
    fn running_process_cwds(&self) -> Result<Vec<ProcessCwd>, PlatformError>;          // 用途：检测构建/活跃进程（macOS 权限受限时返回空+未知）
    fn app_metadata(&self, bundle_path: &Path) -> Result<AppMetadata, PlatformError>;
        // { bundle_id, name, version, executable, team_id, signed, entitlements, is_system, container_metadata..., official_uninstaller: Option<PathBuf> }
    fn trash_item(&self, path: &Path) -> Result<TrashOutcome, PlatformError>;          // R2+ 可选；R1 返回 Unsupported
    fn reveal_in_file_manager(&self, path: &Path) -> Result<(), PlatformError>;
    fn pick_folder(&self, title: Option<&str>, multiple: bool) -> Result<Vec<PathBuf>, PlatformError>;
    fn permission_hint(&self) -> PermissionHint;             // 平台提示（不主动探测 TCC 私有 API）
    fn supports_fd_relative_delete(&self) -> bool;           // macOS/Linux true；Windows false（单独实现）
}

// 注入给核心的其他窄接口（便于测试 fake）
pub trait GitRunner: Send + Sync { fn run(&self, repo: &Path, args: &[&str], envs: &[(&str,&str)]) -> Result<GitOutput, GitError>; }
pub trait BuildLockProbe: Send + Sync { fn is_locked(&self, lockfile: &Path) -> Result<bool, std::io::Error>; }   // Linux/macOS: flock(LOCK_EX|LOCK_NB); Windows 后续实现
```

- **R1 只需实现**：`volume_info`、`running_bundle_ids`/`is_bundle_running`（macOS：`lsappinfo` 或 NSRunningApplication）、`app_metadata`（R2 应用卸载使用；R1 可先返回最小实现）、`reveal_in_file_manager`、`pick_folder`、`permission_hint`、`supports_fd_relative_delete`；`clone_identity` R2；`trash_item` R2+；`running_process_cwds` R2（受限时返回空并标 Unknown）。
- 核心的扫描/执行器不直接调用 `lsappinfo`/`codesign`/`NSWorkspace`；全部经 trait，便于用临时目录与 fake 平台做单测。
- 命令执行（MuxLayer 的 `Command::new("git")` / `"cargo"` / `"codesign"`）在核心内通过窄 trait/封装的 runner 完成——**不经过 shell**（无 `sh -c`），参数数组传参；PATH 查找使用受控环境变量（固定 `PATH=/usr/bin:/bin:/usr/sbin:/sbin:...` 或配置的 cargo 路径），防止受恶意 PATH 影响（对比 Mole 的 PATH 外部工具风险）。

## 3. 三平台映射（R1 仅 macOS 落地；其他为设计边界，不标记为可用）

| 能力 | macOS（R1/R2） | Linux（R7+，设计） | Windows（R7+，设计） |
| --- | --- | --- | --- |
| 卷/挂载 | `statfs`/`statvfs` + `getmntinfo`（经 libc，src-tauri 适配） | `statvfs` + `/proc/self/mountinfo` | `GetDiskFreeSpaceExW` + `GetVolumeInformationW` |
| 系统缓存规则 | `~/Library/Caches`、`~/Library/Logs`、`$TMPDIR`、`/Library/Caches`(只读/受限) | `~/.cache`、`~/.local/share/Trash`、`/var/tmp` | `%LOCALAPPDATA%\Temp`、`%LOCALAPPDATA%`、`%APPDATA%` |
| 应用发现/元数据 | Info.plist + `codesign` + 容器 metadata + LaunchAgents | `.desktop` 文件 + `/usr/share/applications`（无卸载归属体系） | 注册表卸载键 + WinSxS/Store（极复杂） |
| 运行中应用 | `lsappinfo` / `NSRunningApplication` | `/proc` | 进程枚举 + 路径关联 |
| 废纸篓/回收站 | `NSFileManager trashItem`（R2+）；隔离区 rename | XDG trash（R7） | `SHFileOperation`/`IFileOperation`（R7） |
| 构建锁检测 | `flock(.cargo-lock)`（V2 实测）；`/proc` 不可用 | `flock` + `/proc` | Cargo 1.95 在 Windows 使用 LockFileEx；未验证 |
| clone/硬链接统计 | `st_nlink`+inode；`getattrlist` clone-id（R2） | 同 inode；reflink 检测无统一 API | `GetFileInformationByHandle` 文件索引；dedup 未知 |
| 权限模型 | 普通用户 + TCC（FDA 可选） | 普通用户 + polkit（不引入提权） | 普通用户 + UAC（不引入提权） |
| 删除安全 | `rustix::fs::openat/unlinkat`（**R1 实现**） | 同（`rustix` 支持 Linux） | 需独立实现（R7；R1 不编译启用） |

**不做的抽象**：不造「通用插件平台」「跨平台提权框架」「虚拟文件系统」；`PlatformOps` 保持窄接口，随 R2/R3 需求增长再加方法（避免预先设计）。

## 4. 平台可用性声明（诚实边界）

- R1 构建目标：macOS（主）。`crates/muxlayer-cleanup` 在 `cfg(unix)` 下使用 `rustix` 的 fd 相对操作；非 Unix 目标编译时返回明确 `unsupported platform` 错误（`#[cfg(not(unix))]` 的 stub 明确标 `Unsupported`），**不声称 Windows/Linux 可用**。
- `getattrlist` clone-id 与 `getattrlistbulk` 只在 macOS 实现（R2/R5），并带 `ok=false` 回退；未实测前保持 `clone_uncertain=true`。
- 所有平台相关结论（最低系统版本、API 行为）在 `macos-integration.md` 中逐项标注验证状态；`UNKNOWN` 不写成既定行为。

## R0.1 平台层修订（权威）

- **D11 最小 FFI 政策**：核心业务 crate `muxlayer-cleanup` 保持安全 Rust（`unsafe_code = "forbid"`）；优先 `rustix` 等安全封装；必要的 unsafe（如 `getattrlist`/`getattrlistbulk`、NSOpenPanel/NSWorkspace）仅限 `src-tauri/src/cleanup/platform.rs` 最小平台边界；每个 unsafe 块写明安全不变量；提供异常输入与错误路径测试；无法可靠获取的信息标记 `Unknown`，不追求完整统计而引入未验证危险调用；**R1 不默认要求 FFI**（clone-id/应用元数据/废纸篓等 R2+/R5 再评估）。
- **R1 平台能力**：`volume_info`（statfs 可用空间对照）、`reveal_in_file_manager`、`pick_folder`（若 R1 需要目录选择：最小 NSOpenPanel 封装或先文本+路径校验，T0 验证）、`permission_hint`（说明与引导，不探测 TCC 私有 API）、`running tasks` 仅通过 MuxLayer 现有 session_host 只读查询（不读消息内容，不改 Agent Gateway）。
- **R1 不做**：root/Helper/常驻服务、FDA 强制申请、系统设置/启动项修改、LaunchDaemons/PrivilegedHelperTools 写入、废纸篓/跨卷移动（隔离区 R1 无 UI）、FSEvents 监听。
- **跨平台边界**：核心逻辑（扫描/项目模型/统计/保护/计划/历史/执行纯逻辑）共享；平台差异（卷/权限/回收站/应用/进程/FFI）经 `PlatformOps` 或条件模块隔离；R1 仅 macOS 实现并验证；Windows/Linux 仅设计边界与 trait，不标记为可用；执行器 Unix 用 `rustix` 路径，Windows 后续独立实现并验证。
- 工作流/调用不得阻塞 Tauri 异步运行时（`spawn_blocking`/有界线程）；离开清理页面取消任务并释放资源（无后台常驻）。
