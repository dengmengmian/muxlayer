# 权限边界（Permissions）

> 详细系统 API 评估与最低版本见 [`architecture/macos-integration.md`](../architecture/macos-integration.md)；本节给出门禁化结论与用户可见行为。

## 1. 权限原则（硬规则）

1. **普通用户权限**完成 R1–R6 全部能力；GUI 永不以 root 运行；代码中不得出现 `sudo`、`osascript ... administrator privileges`、`AuthorizationExecuteWithPrivileges`、`SMAppService.daemon` 安装、`launchctl bootstrap system` 等提权路径。
2. **不默认申请完全磁盘访问权限（FDA）**：不弹系统 FDA 引导框（系统也不允许 App 直接弹）；不把扫描失败归咎于未开 FDA 而强制引导；仅在结果页/设置页提供说明与「打开系统设置」入口（由用户决定）。
3. **不安装特权 Helper / 常驻服务 / 系统扩展**；不修改系统服务、权限、启动项、网络。
4. **不引导用户关闭 SIP / 系统完整性保护 / 降低安全设置**。
5. **不通过删除配置文件模拟系统级禁用成功**（启动项）。
6. 不假设权限：任何 `EPERM/EACCES` 都是正常结果分支（`permission_denied` / `Blocked`），不是「空目录」或「完成」。
7. 权限被拒绝/撤销后：下次扫描按实际结果重新标注，不缓存旧权限结论。

## 2. 能力 × 权限矩阵（R1–R3 具体能力）

| 能力 | 所需权限 | 实际 API/方式 | 未授权时表现 | R 阶段 |
| --- | --- | --- | --- | --- |
| 扫描用户配置开发根（含项目 `target`/build-dir；R1 仅 Rust 发现、Worktree 只读 git 查询） | 普通用户 | `walkdir` + `lstat` + 只读 `cargo metadata`/git 子进程 | 个别子目录 EPERM → 计入 `permission_denied`，incomplete=true，UI Notice；不可访问显示「—」，不计入容量 | R1 |
| 扫描 `~/Library/Caches`、`~/Library/Logs`、`$TMPDIR` 等系统/应用位置 | 普通用户 | 保守规则+归属证据；不整目录递归 | 权限不足不计入容量；未确认归属不默认 | R4 |
| 读取 `~/Library/Application Support` 应用数据（应用卸载 D 类列出） | 普通用户 | 同上 | 不可读项不展示为可删/标权限不足 | R2/R3 |
| 访问 `~/Desktop`、`~/Documents`、`~/Downloads`（用户选为大文件根或 Downloads 旧安装包 R4） | TCC Files-and-Folders（系统弹窗一次） | POSIX + TCC | 用户拒绝 → `permission_denied`；不反复弹窗（不重试强制） | R4/R5 |
| 访问 `~/Library/Safari`、`~/Library/Mail`、`~/Library/Messages`、部分 `~/Library/Containers` | TCC 保护（需 FDA） | POSIX + TCC | 默认跳过并标注；说明页列出受影响目录 | R2+ 说明；R4 浏览器缓存仅 Chrome 等非 TCC 路径 |
| 读取 Container 元数据 plist | 普通用户（待实测） | `plist` crate 读文件 | 读失败 → 降级 L2（需确认） | R3 |
| 读取 LaunchAgent plist（用户级） | 普通用户 | `plist` crate | 读取失败 → Unknown | R3 |
| 读取 `/Library/LaunchDaemons`、`/Library/PrivilegedHelperTools`（只读展示） | 普通用户可读（V4 目录元数据可读；文件内容未逐一验证） | 只读 | 不可读 → 忽略并说明 | R3 可选 |
| 查看其他应用签名/TeamID | 普通用户 | `codesign -dv` / `-d --entitlements` 子进程 | 失败 → 证据缺失不默认 | R3 |
| 运行状态检测 | 普通用户 | `lsappinfo`/NSRunningApplication | 失败 → 未知 → 阻止缓存/卸载默认 | R2/R3 |
| `git` 只读查询与 `git worktree remove` | 普通用户 + 目录写权限 | `git` 子进程（无 shell） | 失败 → Skipped/Failed 原因 | R2 |
| `cargo metadata --no-deps`、`rustc -vV`、`flock(.cargo-lock)` | 普通用户 | 子进程/文件锁 | 失败 → 该项 Unknown/不清理 | R1/R2 |
| 删除/隔离用户目录内文件 | 普通用户 + 父目录写权限 | `rustix` fd 相对 `unlinkat`/rename | EPERM → Blocked(permission_denied) | R1 |
| 删除 `/Applications` 应用（用户安装） | 普通用户（通常有写权限） | 隔离 rename 到用户隔离区（同卷） | 不可写 → Blocked 并说明 | R3 |
| 停止/卸载系统级 LaunchDaemon、删除 `/Library/*`、PrivilegedHelper | **需要 root** | — | 标记 `Blocked(admin_required)`；只读展示 + 引导官方卸载器/系统设置；**不提权** | 永不自动 |
| 启动项启用/禁用 / SMAppService 管理 | 系统设置用户确认/SMAppService 能力 | R6 评估 | 只读展示 + 打开系统设置引导 | R6（DEFER） |
| 外置卷/网络卷清理 | 卷可写但 R1 不写 | — | 只读分析；提示仅支持分析 | R5+ 评估 |
| 清理隔离区/恢复 | 普通用户 | 隔离根在 app data 目录（0700） | 权限错误 → 报告 | R1 |

## 3. 代码层禁止清单（可由 CI grep/审查检查）

- 禁止：`sudo`、`osascript`、`AuthorizationCreate`/`AuthorizationExecuteWithPrivileges`、`SMJobBless`、`SMAppService.daemon`/`.agent` 注册、`launchctl bootstrap|bootout system`、`chmod -R`/`chown`、`chflags`、`csrutil`、`spctl --master-disable`、`tccutil`、`defaults write` 修改系统/其他应用偏好（除 MuxLayer 自身设置）、`security add/delete-*`（Keychain 修改）。
- 禁止：`Command::new("sh"|"bash"|"zsh")` 执行项目/清理脚本（`git`/`cargo`/`rustc`/`codesign`/`lsappinfo`/`mdls`/`pkgutil` 白名单子进程参数数组除外；`git worktree remove` 加 `-c core.hooksPath=/dev/null` 验证后列入白名单）。
- 禁止：对非用户选择根进行递归扫描（默认 `$HOME` 全递归）——开发根必须显式配置；智能清理根固定内置规则范围。
- 禁止：把 `permission_denied` 当 0 大小或忽略不计（必须计数、展示、使 `incomplete=true`）。

## 4. 用户体验文案（权限相关）

- 首次进入：「仅读取文件元数据，不读取文件内容，不上传任何数据；MuxLayer 不会以管理员身份运行，也不会强制申请完全磁盘访问权限。」
- 权限受限 Notice：「有 N 个目录因权限不足未扫描（约 X 未计入）。MuxLayer 不会以管理员身份运行，也不强制申请完全磁盘访问权限。」[查看受影响目录]
- 权限说明弹窗：列出受影响目录及原因（TCC）；说明可在系统设置手动添加 MuxLayer 到完全磁盘访问权限；说明管理员项会被跳过并引导官方卸载器。
- 管理权限项：`Blocked(admin_required)` +「需要管理员权限：MuxLayer 不会自动提权；请使用应用官方卸载器或在系统设置中手动处理。」

## 5. R0 实测/未实测权限结论

- V4 只读探测：`lsappinfo list`、`launchctl list`、`launchctl print gui/<uid>`、`pkgutil --pkgs`、`codesign -dv`、`mdls`、`plutil` 均可用（无授权弹窗）。
- 未实测（`UNKNOWN`）：TCC 内容访问行为（含 `~/Library/Containers/com.apple.Safari` 内容）、`Container.plist` 读取、FDA 授权后行为、`SMAppService`/`sfltool dumpbtm`、`trashItem`、`getattrlist` clone-id、`open` 深链。以上进入 R2/R3 实测任务，不写入「已支持」。

## R0.1 权限结论（权威）

- **D7**：第一版无 root、无管理员身份 GUI、无新增常驻特权服务、无新增 Privileged Helper、不强制 Full Disk Access、不默认申请系统敏感权限、不要求关闭系统保护机制；普通用户权限可完成的能力优先；不可访问目录如实展示（`—`/无法访问），不计为 0 占用或已清理。
- **D11**：平台层可按需使用最小 FFI（如 `getattrlist`/`getattrlistbulk` 用于 clone-id/物理占用），前提：核心业务 crate 保持安全 Rust、优先稳定安全封装（如 `rustix`）、unsafe 仅限最小平台边界、安全不变量说明、异常输入与错误路径测试、无法可靠获取时标未知、不为追求完整统计引入未经验证危险调用；**R1 不默认要求 FFI**。
- 应用/系统级操作（`/Library`、LaunchDaemons、PrivilegedHelperTools、系统扩展）只读或跳过，引导官方卸载程序/系统设置，不尝试提权。
- 不修改系统设置/启动项/权限；无后台 daemon；离开清理页面取消扫描任务并释放资源（R1 不常驻）。
