# 原生适配接口（P0 TODO）

- apple/：macOS + iOS Network Extension、Packet Tunnel、Swift FFI、App Group、签名/权限
- windows/：Windows Service、TUN 驱动/分发、DNS/路由事务与非提升用户 Agent
- android/：VpnService、Rust JNI、排除 VPN 自身 socket、后台生命周期

当前目录仅存放规划，不包含任何已实现的系统 VPN Host。P0 验收必须在真实设备完成。