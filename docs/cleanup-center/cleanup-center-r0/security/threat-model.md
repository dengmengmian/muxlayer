# 威胁模型（Threat Model）

> **R0.1 增补威胁**（已纳入原型保护与负控）：① `.env`/密钥等 ignored 文件通过「隔离后移除」绕过永久保护 → 已废除该流程，永久阻止（无绕过入口）；② 仅内容证据（patch-id/squash/tree/merge-tree）被当作已集成导致误移除 → 降级为「疑似」仅人工审查；③ 隐藏已选项被静默执行/忽略 → 底部栏/提示显式展示隐藏数量金额并可取消，计划含隐藏项；④ 零选择/重复点击确认/取消后重放 → 禁用、计划执行一次、取消无记录；⑤ 计划生成后状态变化 → 复核仅跳过/缩小；⑥ 构建锁检查一次后释放 → 持锁覆盖删除，锁缺失/变/替换/未验证→保守阻止；⑦ 共享 target/容器/受保护对象经全选或父级勾选绕过 → 全选/组选/后端二次过滤均拒绝；⑧ 权限不足被当作 0 占用或已清理 → 「—/无法访问」不计入；⑨ 隔离区恢复覆盖 → 冲突保留；⑩ 用户文案暴露内部错误/术语 → 技术详情折叠，错误用户可理解、不显示堆栈。


> 依据：`research/comparison-matrix.md` 的安全教训、`architecture/cleanup-execution.md`、`security/filesystem-safety.md`。方法：资产 → 信任边界 → 威胁源 → 攻击/误操作路径 → 对策 → 残余风险。范围：MuxLayer Cleanup Center（R1–R6）；不涉及网络中心/网关自身威胁模型。

## 1. 资产（按不可逆损失排序）

| 资产 | 例子 | 损失性质 |
| --- | --- | --- |
| 源代码与未提交修改 | 工作树文件、staged/untracked/ignored（`.env`） | 不可逆（离开 git 对象/reflog 范围） |
| 用户数据与个人成果 | 文档、照片图库、聊天记录、数据库、VM 磁盘 | 不可逆 |
| 凭据与密钥 | `~/.ssh`、`~/.gnupg`、Keychain、`~/.cargo/credentials`、`.env`、API keys | 泄露/不可逆 |
| Git 提交历史与分支 | 未合并/未推送提交、detached HEAD、分支引用 | 分支误删后仅 reflog/远端可恢复 |
| 可重建产物与缓存 | target、node_modules、Caches | 可恢复（时间/网络成本） |
| 系统关键数据 | `/System`、`/Library` 系统级、启动项 | 系统不可用（本产品禁止访问） |
| 清理历史/隔离区记录 | DB 行、隔离文件 | 恢复能力丢失 |
| 用户对工具的信任 | 虚假「已释放」数字、隐藏失败 | 产品信誉 |

## 2. 信任边界

```
[不可信输入] 用户文件系统路径/文件名/符号链接/硬链接/挂载点/非 UTF-8 名/malicious repo（hooks、恶意 Worktree 布局、.cargo/config）
      │ （扫描器：只读、不跟随 symlink、不执行项目代码）
[核心 crate muxlayer-cleanup] ── 计划/复核/白名单 ──► [执行器：fd 相对操作、保护策略]
      ▲                                                   │
[用户确认 UI] ── confirmToken（仅主窗口命令）               ▼
      ▲                                        [文件系统 / 隔离区 / SQLite]
[适配层 src-tauri 平台实现] ◄── 系统 API（Info.plist/codesign/launchctl 只读/git 子进程/普通用户权限）
[外部 Agent/模型] ✕ 无直接入口（R1–R2 无 MCP；不暴露删除/计划接口）
```

## 3. 威胁源与对策（含误操作=非恶意但同样致损）

| # | 威胁 | 典型路径 | 现有对照教训 | 对策（设计层） | 残余风险 |
| --- | --- | --- | --- | --- | --- |
| T1 | 误删源代码/未提交修改 | 规则误命中项目目录；Worktree 移除前未查未跟踪/ignored 文件 | Worktrunk 不保护 ignored；Kondo 仅目录名 | 保护策略（`.git`/源码永不作为规则目标）；Worktree 移除前 `status --porcelain=v2 --ignored=matching`；ignored 非产物一律阻止；移除后分支保留 | 用户显式「移入隔离区后移除」可能漏掉未列出的 ignored（我们扫描全部 ignored，`--ignored=matching` 列出） |
| T2 | 路径穿越 / 符号链接逃逸 | 扫描后目录被替换为 symlink；父目录 symlink；规则路径 `..` | Mole 祖先 symlink 漏洞教训；Kondo `-L` 越界 | fd 相对操作 + 每段 `openat(O_NOFOLLOW)`；`lstat` 身份复核 `(dev,ino,type,size,mtime)`；递归中跳过 symlink/跨挂载点 | 内核级 TOCTOU 剩余窗口（fstatat→unlinkat 之间被替换）：同 uid 恶意进程可换名，Ubuntu 无完美原子；概率低且影响限于白名单根内 |
| T3 | 删除共享/系统数据 | 把 Group Container 当应用专属；把 `/Library` 项纳入自动删除；TeamID 推断 | Pearcleaner 名称启发式/`AppInfo.system` 未用；Lemon 全名匹配 | 证据分级（L1/L2/L3）；共享容器检查其他已安装应用 entitlements；系统路径 `admin_required` Blocked；F 类硬禁止 | 第三方 entitlement 读取失败时容器标 Unknown（不默认） |
| T4 | 删除正在使用的构建产物 | Cargo 正在编译时清理 target/deps | cargo-sweep 无锁检测 | `.cargo-lock` `flock(LOCK_EX|LOCK_NB)`（V2 实测 EWOULDBLOCK）；复核 metadata 目录未变；构建中整 profile Blocked | 直接运行 `rustc`/非常规工具不持锁 → 无法检测（标 UNKNOWN；仅影响 B 类用户主动模式） |
| T5 | 删除正在运行的 Worktree/Agent 工作 | Agent 任务活跃、构建锁、应用运行中 | Agentdisk macOS `processes_using` 恒空 | MuxLayer session_host 只读活跃状态 → 阻止；`.cargo-lock` → 阻止；外部 Agent → 未知强提示（不假装确认）；应用运行中 → 阻止卸载/缓存 | 外部 Agent 活跃无法感知（已如实提示，不静默） |
| T6 | 恶意仓库/项目代码执行 | 项目 `.config/wt.toml` hooks、`.git/hooks`、`build.rs`、npm scripts、恶意 `.cargo/config`（rustc wrapper） | Worktrunk `sh -c` 项目 hooks；Mole `$EDITOR`/远端脚本 | 不为清理运行任何项目脚本/hooks；不调用 `cargo build`/`clean`；`cargo metadata --no-deps` 理论上不执行 build.rs（V2 行为；**注意**：`.cargo/config` 的 rustc wrapper 仅在 build 时用，metadata 不触发；R2 需测试恶意 `.cargo/config` 下 metadata 无代码执行）；git 调用固定参数 + `GIT_OPTIONAL_LOCKS=0` 只读；`git worktree remove` 加 `-c core.hooksPath=/dev/null`（R2 验证） | git alias/config 注入？我们用绝对 git 与显式子命令；环境继承受控（净化 `GIT_*`/`CARGO_*` 变量） |
| T7 | 凭据/隐私泄露 | 日志写路径/内容；扫描结果外发；MCP 暴露数据 | Agentdisk MCP 返回 confirm code；Mole 无遥测（可参考） | 不联网、不上传；日志不打文件清单/内容；事件只含数字/枚举；结果不持久化到磁盘（历史只摘要+路径）；不读文件内容（除重复文件候选，hash 后丢弃） | 历史表存路径（本地 DB 0600）；用户本地设备可见（可接受）；文档提示 |
| T8 | 竞态/计划漂移 | 扫描后文件变化、被替换、目录重命名、挂载点替换、应用被打开、Git 状态变化 | Agentdisk recheck 仅比 newest_mtime | 计划 10 分钟 TTL + scan generation + 逐项身份复核 + 保护重跑 + guard 重检；任何不符 → Skip；新增文件 → mtime/count 变化或 ENOTEMPTY | 极端竞态：删除过程中并发写入新文件 → 新文件保留（ENOTEMPTY），不丢 |
| T9 | 失败伪装成功/统计欺骗 | 删除失败仍计 bytes；把隔离/废纸篓计入释放；clone 去重虚增 | cargo-sweep 失败仍计数；Agentdisk Freed=计划快照 | 只有成功 unlink 的项按文件实际 blocks 累加；隔离字节单列；前后 statfs 对照；clone/硬链接保守；UI 双数字 | APFS clone 部分共享估算仍可能偏大（标注） |
| T10 | 权限提升/越权 | 请求 root/helper 以删 `/Library`；请求 FDA 强制；daemon 鉴权缺陷 | Lemon daemon 未调用鉴权；Pearcleaner root bash；Mole sudo | 永不 root/不装 Helper/不调用授权 API；仅用户手动 FDA；不提供任意命令/任意路径删除接口；plan/restore 仅按 id | 无 |
| T11 | 隔离区逃逸/恢复覆盖 | 隔离路径被替换 symlink；恢复覆盖原路径新文件；journal 丢 | Agentdisk restore 不校验 Git、仅 rename | containment（`strip_prefix` + openat O_NOFOLLOW + dev/ino 比对）；原路径存在 → RestoreConflict；两阶段 journal + 启动对账；恢复只按 DB entry id | 用户手动移走 DB/隔离区文件 → 对账报 RecoveryRequired（不自动删） |
| T12 | 接口滥用 | 非用户进程调用 Tauri 命令执行删除；前端伪造 itemIds | — | plan 必须由 scan 结果生成且执行需 confirmToken（只返回给主 webview 的 invoke 响应，不落入日志/事件）；Tauri 主窗口 capability 已限制（仅主窗口 webview）；不暴露 MCP；命令参数校验；单飞执行 | 同用户恶意进程可调用 Tauri IPC（桌面应用常规边界；本地攻击者已有同权限）；不提供更高权限 |
| T13 | 规则误判/回归 | 新规则匹配太宽（如 `~/Library/Caches` 全删） | Lemon 规则少而旧；kondo 目录名 | 规则 schema 受限（白名单路径/条件）；A 类默认勾选需 Certain；每条规则单测（命中/不命中/默认/守卫）；保护优先；复核 | 规则升级发版前必须跑回归套件（`validation/test-strategy.md`） |
| T14 | 资源耗尽/卡死 UI | 百万文件扫描占内存、阻塞主线程、频繁事件 | V5 性能；kondo UI 同步 size_dirs 卡顿 | spawn_blocking + 流式聚合 + 候选上限 + 100ms 节流 + 单飞 + 可取消 + 分页 IPC；离开页面取消 | 超大目录/网络卷扫描时间不可控 → 仅本地卷；提示可取消 |
| T15 | 供应链/许可证 | 引入 GPL/Commons Clause 代码；新依赖 CVE | Lemon/Mole GPL；Pearcleaner 非 OSI | 仅 MIT/Apache 依赖；不复制受限代码；新依赖仅 walkdir/rustix/plist（已在 lock）；`deny.toml` 检查（现有仓库有 deny 配置） | 许可证法律解释待法务确认（非工程保证） |

## 4. 安全优先级裁决（写进实现的硬不变量）

1. 保护策略优先于一切规则/检测器/用户勾选（用户不能通过勾选解除内置保护）。
2. 不确定 → 不删（fail-closed）：Unknown 证据/归属/合并状态/锁状态 → 不默认、不可自动移除。
3. 执行前复核失败 → 跳过且展示原因，绝不「重试强制」。
4. 只允许白名单根内操作；路径由扫描结果/DB 记录决定，命令不接受任意删除路径。
5. 无提权路径（代码里不得出现 sudo/osascript/authorization/privileged helper 调用）。
6. 所有统计/状态按实际结果生成；不虚报。
7. 不执行项目代码、不联网上传扫描数据。

## 5. 残余风险接受清单

- APFS clone 部分共享/本地快照空间无法精确统计（已标注）。
- 外部 Agent 活跃状态不可知（已标注并强提示）。
- 同 uid 恶意进程 TOCTOU 窗口（局部且限白名单根）。
- 用户主动选择「直接删除」A 类后无法恢复（确认弹窗明示）。
- 用户在隔离区手动修改/删除文件导致恢复失败（检测并提示）。
- macOS 版本升级导致 TCC/系统 API 行为变化（每次版本矩阵复测；见 `macos-integration.md` UNKNOWN）