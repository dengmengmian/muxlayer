# Windows Host（P0 实现）

状态：**CI VM 构建与 Service 数据面 PASS；Windows 10/11 目标真机 BLOCKED；直连 Wintun selftest FAIL（未解决）**。
本目录包含正式架构的 Wintun Host、Windows Service、命名管道控制通道与安装脚本。GitHub Actions Windows Server VM 已真实安装服务并完成 Wintun IPv4/IPv6 ICMP 数据面；尚无 Windows 10/11 目标机器、代码签名或 Wintun 商业分发法律复核。

## 已执行的 CI 证据（2026-11-26）

- `cargo test --workspace`、release 服务构建、Tauri Windows backend check：PASS。
- `install-service.ps1` 安装并启动 LocalSystem 服务；`\\.\pipe\meshvia-control` Probe：PASS。
- 通过服务启动 10.89.0.1/24 + fd89::1/64 隧道；IPv4/IPv6 ICMP 自测均 `passed=true`，回包校验和有效；Stop 后 `vpn_status=disconnected`、runtime 清空：PASS（连续两次运行）。
- 直连 `meshvia-wintun-selftest.exe`（runner 管理员用户上下文）：接口/地址/路由正确、包已注入且校验和有效，但 Windows 无回包；邻居表中 `10.88.0.2`/`fd88::2` 为 `Unreachable`。防火墙 allow 规则已确认在 ActiveStore 生效，5 秒预热无效。原因尚未完全闭环；判别实验因 GitHub Actions 计费上限未执行。
- 证据：`docs/roadmap/p0-evidence/closure/`。

**注意：CI VM 不是 Windows 10/11 目标真机验收；直连 FAIL 未解决，不得据此宣称 Windows P0 PASS。**

## 结构

- `meshvia-windows-host/src/host.rs`：Wintun 动态加载（不提交 DLL）、虚拟网卡读写、IP Helper 地址配置、路由/DNS 事务（仅作用于 MeshVia 自建适配器）、接口变化监控。
- `meshvia-windows-host/src/service.rs`：LocalSystem Windows Service、受 ACL 限制的命名管道、类型化控制协议（与 macOS 宿主/Tauri 客户端相同）。
- `install-service.ps1`：安装脚本，写入安装用户 SID 的 allowlist，并限制配置目录 ACL。
- `meshvia-vpn-host.exe`：服务可执行文件。
- `meshvia-wintun-selftest.exe`：CI VM 诊断用 Wintun 数据面 selftest（非出货路径）。

## 关键实现约束（本轮修复）

- 地址必须通过 `WintunGetAdapterLUID` + `CreateUnicastIpAddressEntry` 写入；`netsh ... set address` 在 Wintun 上会退出 0 但不生效。
- Windows 会为接口地址自动创建 on-link 前缀路由；添加路由时跳过重复前缀，停止时先回滚路由/DNS lease 再关闭隧道。
- 服务退出前必须停止活动 runtime，避免遗留 lease/适配器。
- 崩溃后若适配器已存在，使用 `WintunOpenAdapter` 重新打开并幂等应用配置。
- 直连 selftest 的邻居解析问题未解决；不得用关闭防火墙、静态邻居 hack 或降低自测标准规避。

## 安全边界

- 服务运行在 LocalSystem，只执行 VPN 控制命令；不提供 Shell、文件、桌面或 Publish。
- 命名管道 DACL 仅授予 SYSTEM、Administrators 和安装用户；其他本地用户不能连接。
- 不关闭防火墙、不修改全局 ACL、不永久提升普通用户。
- 路由/DNS 只配置 `MeshVia-<instance>` 适配器；停止时删除路由、DNS 恢复 DHCP。
- `service.json` 只含允许用户 SID；目录 ACL 限制为 SYSTEM/Administrators 可写。
- P0 未验证 Authenticode 签名，状态中 `signed_build=false`，不得宣传为签名构建。

## Wintun 许可证门禁（重要）

仓库**不包含** `wintun.dll`。Wintun 的许可证与商业再分发条件必须完成审查（ADR-0004）后才能分发。安装脚本要求调用者显式提供已获授权的 DLL。未完成许可证审查前，不得将 Wintun 随 MeshVia 发布。

## 构建（需 Windows 10/11 + Rust MSVC + VS Build Tools）

```powershell
cargo build --release -p meshvia-windows-host
# 产物：target\release\meshvia-vpn-host.exe
```

服务名固定为 `MeshViaVpnHost`；Tauri 客户端使用 `\\.\pipe\meshvia-control`。

## 安装与测试（真实 Windows）

1. 准备合法来源的 `wintun.dll`。
2. 在目标用户（通过 UAC 提权）的 PowerShell 运行 `install-service.ps1 -BinaryPath ... -WintunDllPath ...`。
3. 启动 MeshVia Tauri 客户端，Probe 应显示 `platform=windows`、`packet_tunnel=true`（DLL 可加载）。
4. 启动本地测试隧道，观察服务日志 `%ProgramData%\MeshVia\service.log`。
5. 运行 IPv4/IPv6 自测，必须由 Windows 网络栈真实回包。
6. 停止隧道，确认路由删除、DNS 恢复，适配器关闭。
7. 记录构建、服务安装、事件日志、抓包/自测输出与 Git SHA。

在完成上述真实机器步骤并提供证据之前，Windows 平台不得标记为 PASS。

