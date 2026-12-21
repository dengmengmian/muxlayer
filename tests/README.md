# Test strategy

初始 Rust 单元测试验证 opaque ID、协议版本协商、Core 实例生命周期及 Remote 权限默认拒绝。CI 不能代替四端实机 VPN/TUN、NAT、跨运营商、Mesh、多跳、远程执行或公网 Publish 的真实证据。

后续建立 protocol、security、network-lab、cross-platform、soak 与 release 门禁；每条结果绑定测试步骤、OS/架构/网络、Git SHA 和证据链接。