# MuxLayer Cleanup Engine R9 — Windows 验收包（Batch A.1）

这些脚本只用于在 **Windows 10/11 真机** 上复验原生实现；在 macOS 上无法执行，
本批次未在 Windows 真机运行（`WINDOWS_NATIVE_RUNTIME = BLOCKED`）。

## 脚本清单

| 文件 | 作用 | 权限 |
|---|---|---|
| `acceptance.ps1` | 原生枚举 PoC 基线夹具扫描 + USN 枚举 | 普通用户（USN 可选管理员） |
| `inventory-validation.ps1` | 受控夹具上的原生枚举字段/身份/链接数/稀疏/重解析点校验 | 普通用户 |
| `index-validation.ps1` | `muxlayer-index` 全量构建、查询、崩溃恢复与重建 | 普通用户 |
| `incremental-validation.ps1` | `ReadDirectoryChangesW` + USN 连续性驱动的增量刷新与事件丢失回退 | 普通用户 |
| `coverage-validation.ps1` | 真实 `coverage_json`、错误分类、排除范围与部分成功状态 | 普通用户 |
| `benchmark.ps1` | 受控夹具 / 可选真实只读目录的基准（不修改用户文件） | 普通用户 |
| `desktop-validation.md` | 真实 Tauri Desktop 手工/脚本化验收清单（D01–D30 口径） | 普通用户 |

## 安全边界

- 所有写入（夹具、索引数据库、输出）都位于 `%TEMP%\muxlayer-r9-a1-<唯一 ID>\`。
- 脚本结束前只清理自己创建的该目录（校验路径前缀与归属）；**不会删除用户文件**。
- 不关闭 Defender/防火墙，不修改系统安全策略，不自动安装工具链。
- 普通用户是默认运行条件；USN 卷句柄在部分配置下需要管理员，失败时脚本必须
  标明 `standard-user fallback`，不得把 Mock/跳过结果标成通过。
- 真实目录（`-RootPath`）仅只读扫描，索引数据库写到临时目录。

## 用法示例

```powershell
powershell -ExecutionPolicy Bypass -File .\inventory-validation.ps1 -RepoRoot ..\..\..\..
powershell -ExecutionPolicy Bypass -File .\index-validation.ps1 -RepoRoot ..\..\..\.. -Scale 100000
powershell -ExecutionPolicy Bypass -File .\incremental-validation.ps1 -RepoRoot ..\..\..\..
powershell -ExecutionPolicy Bypass -File .\coverage-validation.ps1 -RepoRoot ..\..\..\..
powershell -ExecutionPolicy Bypass -File .\benchmark.ps1 -RepoRoot ..\..\..\.. -OutJson .\a1-bench.json
```

每个脚本输出结构化 JSON（`status`: `PASS` / `FAIL` / `BLOCKED`，并带 `checks[]` 与原始测量），
失败时以非零退出码结束。未构建/未找到所需 `cargo` 或二进制时输出 `BLOCKED`，
不会伪造通过。
