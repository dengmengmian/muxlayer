import SwiftUI

@main
struct MeshViaIOSApp: App {
    var body: some Scene {
        WindowGroup {
            ContentView()
        }
    }
}

struct ContentView: View {
    @StateObject private var model = IOSViewModel()

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text("MeshVia iOS · P0")
                        .font(.largeTitle.bold())
                    Text("本地虚拟网卡与 Rust Core 适配验证。此页面不加入 Mesh，也不提供远程控制。")
                        .font(.footnote)
                        .foregroundStyle(.secondary)

                    GroupBox("系统 VPN") {
                        VStack(alignment: .leading, spacing: 8) {
                            LabeledContent("状态", value: model.statusLabel)
                            LabeledContent("配置", value: model.configured ? "已安装" : "未安装")
                            LabeledContent("签名", value: model.signed ? "已验证团队签名" : "未验证")
                            if let detail = model.detail {
                                Text(detail)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }

                    HStack {
                        Button(model.running ? "停止隧道" : "启动本地测试隧道") {
                            model.toggleTunnel()
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.busy)
                        Button("刷新") { model.refresh() }
                            .disabled(model.busy)
                    }

                    if let snapshot = model.snapshot {
                        GroupBox("运行时") {
                            VStack(alignment: .leading, spacing: 6) {
                                LabeledContent("状态", value: snapshot.state.rawValue)
                                LabeledContent("代次", value: String(snapshot.generation))
                                LabeledContent("接收包", value: String(snapshot.metrics.packetsIn))
                                LabeledContent("发送包", value: String(snapshot.metrics.packetsOut))
                                if let error = snapshot.lastError {
                                    Text("错误 \(error.code): \(error.context ?? "")")
                                        .font(.caption)
                                        .foregroundStyle(.red)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }

                        HStack {
                            Button("IPv4 自测") { model.selfTest(.v4) }
                                .disabled(model.busy || !model.running)
                            Button("IPv6 自测") { model.selfTest(.v6) }
                                .disabled(model.busy || !model.running)
                        }
                    }

                    if let report = model.selftest {
                        GroupBox("最近自测") {
                            VStack(alignment: .leading, spacing: 6) {
                                LabeledContent("结果", value: report.passed ? "通过" : "未通过")
                                LabeledContent("请求长度", value: "\(report.requestLen) B")
                                LabeledContent(
                                    "回包长度",
                                    value: report.replyLen.map { "\($0) B" } ?? "无"
                                )
                                if let micros = report.rttMicros {
                                    LabeledContent("RTT", value: String(format: "%.2f ms", Double(micros) / 1000.0))
                                }
                                if let error = report.error {
                                    Text("错误 \(error.code): \(error.context ?? "")")
                                        .font(.caption)
                                        .foregroundStyle(.red)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
                .padding()
            }
        }
    }
}

@MainActor
final class IOSViewModel: ObservableObject {
    @Published var statusLabel = "读取中"
    @Published var configured = false
    @Published var signed = false
    @Published var detail: String?
    @Published var busy = false
    @Published var snapshot: RuntimeSnapshot?
    @Published var selftest: SelfTestReport?

    private let tunnel = TunnelManager()
    private lazy var config = Self.localTunnelConfig()

    init() {
        refresh()
    }

    var running: Bool {
        snapshot?.state == .running
    }

    func refresh() {
        Task {
            let status = await tunnel.status()
            statusLabel = status.vpnStatus.rawValue
            configured = status.vpnConfigured
            signed = status.signedBuild
            detail = status.detail
            snapshot = await tunnel.snapshot()
        }
    }

    func toggleTunnel() {
        guard !busy else { return }
        busy = true
        Task {
            do {
                if running {
                    try await tunnel.stop()
                } else {
                    try await tunnel.start(tunnel: config)
                }
                detail = nil
            } catch {
                detail = error.localizedDescription
            }
            busy = false
            refresh()
        }
    }

    func selfTest(_ family: IpFamily) {
        guard !busy else { return }
        busy = true
        Task {
            do {
                selftest = try await tunnel.selfTest(family: family, timeoutMs: 5_000)
            } catch {
                detail = error.localizedDescription
            }
            busy = false
            refresh()
        }
    }

    private static func localTunnelConfig() -> TunConfig {
        let networkId = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        return TunConfig(
            instanceId: "ios-local",
            networkId: networkId,
            displayName: "MeshVia iOS P0",
            addresses: [
                TunAddress(address: "10.88.0.2", prefixLen: 24),
                TunAddress(address: "fd88::2", prefixLen: 64),
            ],
            mtu: 1420,
            routes: [
                Route(destination: "10.88.0.0", prefixLen: 24),
                Route(destination: "fd88::", prefixLen: 64),
            ],
            dnsServers: [],
            splitTunnel: true
        )
    }
}
