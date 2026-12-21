# Android Host（P0 实现）

状态：**CI APK 构建/JNI/Manifest/签名/对齐 PASS；真机 BLOCKED（无 Android 设备）**。
本机没有完整 Android SDK/NDK/JDK 17 与真实设备；APK 已由 GitHub Actions 使用真实 SDK 35 / NDK r27 构建并检查，但尚未安装到设备执行 VpnService 授权与包收发验收。

## 已执行的 CI 证据（2026-11-26）

- `gradle assembleDebug` 构建成功；APK `com.meshvia.android`，版本 0.1.0，`minSdk=26`，`targetSdk=35`。
- 双 ABI `arm64-v8a`、`x86_64` 均包含 `libmeshvia_jni.so` 与 `libmeshvia_ffi.so`。
- `nm -D` 校验 `Java_com_meshvia_core_MeshViaCore_nativeCreate` 符号存在。
- Manifest 包含 `BIND_VPN_SERVICE`、`foregroundServiceType=specialUse` 与 VPN Service 声明。
- `apksigner` APK Signature Scheme v2 校验通过；`zipalign -c -v 4` 通过；签名证书为 **Android Debug**，不是发布签名。
- 证据：`docs/roadmap/p0-evidence/closure/android-apk.txt`。

**注意：APK 构建成功不等于 VpnService 授权、TUN 包收发、protect 或后台行为已验证。**

## 已实现

- Kotlin `VpnService`：`Builder.establish()` 真实虚拟网卡、IPv4/IPv6 地址与路由、MTU、阻塞读写、前台服务与通知、`onRevoke`、屏幕休眠/唤醒、`ConnectivityManager` 网络变化。
- Rust JNI（`crates/meshvia-jni`）：`nativeCreate/Start/Stop/PushInbound/DrainOutbound/NextEvent/Snapshot/SelfTest/PushNetworkChange`，所有 JNI 边界 catch panic。
- `VpnService.protect` 桥：Kotlin `SocketProtector` -> Rust `SocketProtector`；核心创建 underlay socket 时会调用（P0 尚未创建 underlay socket，能力标记在注册后为 true）。
- 包泵：TUN fd 读取线程 -> Rust inbound；20ms/10ms 定时 drain -> TUN 写出。
- 回环自测：向 TUN 写入合法 ICMP Echo，必须由 Android 网络栈真实回包。
- 前台通知、`START_STICKY` 配置持久化、错误/快照广播。
- `MeshViaBridge`：供 Tauri Android 集成调用的稳定 Kotlin 入口。
- 安全：不关闭系统 VPN 授权、不使用私有 API；split tunnel 仅路由虚拟网段。

## 构建前提（CI 已具备；本机缺失）

- JDK 17
- Android SDK Platform 35 / Build Tools 35
- Android NDK（r27 或兼容版本）
- `cargo-ndk`
- Rust targets：`aarch64-linux-android`、`x86_64-linux-android`

## 构建步骤

```bash
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
export ANDROID_HOME=... ANDROID_NDK_HOME=...
cd native/android
gradle assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb logcat -s MeshViaVpn
```

Gradle 的 `cargoNdkBuild` 任务会从仓库根目录构建 `meshvia-jni`，输出到 `app/src/main/jniLibs`。

## 真机验收步骤

1. 安装 APK，打开 MeshVia P0。
2. 点击启动，确认系统 VPN 授权对话框。
3. `adb shell ip addr` / VpnService 日志确认 tun 接口与 10.88.0.2、fd88::2。
4. 运行 IPv4/IPv6 自测，确认 `passed=true`、回包长度与 RTT；保存 logcat。
5. 停止，确认 tun 消失、通知移除、网络恢复。
6. 撤销 VPN 权限（设置或 `onRevoke`），确认服务停止且无残留。
7. Wi-Fi/蜂窝切换、后台/锁屏、进程被杀后行为记录。
8. 抓包确认没有隧道自回环；P1 创建 underlay socket 后确认 `protect(fd)` 返回 true。

模拟器、JVM 单元测试或 APK 编译成功都不能替代以上真机证据。

## Tauri 2 集成路径

- Tauri Android App 与 `MeshViaVpnService` 在同一 APK；`MeshViaBridge.start/stop/snapshotJson` 作为 Kotlin API。
- Tauri Rust 侧通过 JNI 调用 `MeshViaBridge`，或通过 Tauri 插件转发；WebView 不直接持有 VpnService 权限。
- 系统 VPN 授权必须由 Activity（Tauri MainActivity）调用 `VpnService.prepare` 获得。
- P0 未生成 Tauri Android 工程；需在有 SDK 的环境执行 `tauri android init` 并合入本模块。

## 未验证 / 风险

- 真机 VpnService 授权、TUN 包收发、`protect`、前台服务生命周期、`START_STICKY` 重连。
- 厂商后台限制、Doze、VPN 互斥、IPv6-only 网络未测试。
- `.so` 的 JNI 符号已在 CI 校验，但未在设备加载运行。
- debug APK 不是发布签名；发布签名/ProGuard/ABI 策略未建立。
