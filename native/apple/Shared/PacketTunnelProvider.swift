import Foundation
import Network
import NetworkExtension
import os

/// Packet Tunnel provider shared by macOS and iOS. It owns the real virtual
/// interface, pumps packets between the OS and the portable Rust core, and
/// exposes typed provider messages for snapshot/selftest.
final class PacketTunnelProvider: NEPacketTunnelProvider {
    private let engineQueue = DispatchQueue(label: "com.meshvia.tunnel.engine")
    private let pumpQueue = DispatchQueue(label: "com.meshvia.tunnel.pump")
    private let selftestQueue = DispatchQueue(label: "com.meshvia.tunnel.selftest")
    private let logger = Logger(subsystem: "com.meshvia.app.tunnel", category: "packet-tunnel")

    private let stateLock = NSLock()
    private var engineStorage: MeshViaEngine?
    private var stoppingStorage = false
    private var outboundTimer: DispatchSourceTimer?
    private var eventTimer: DispatchSourceTimer?
    private var pathMonitor: NWPathMonitor?
    private var outboundBuffer = [UInt8](repeating: 0, count: 65_535)

    private func currentEngine() -> MeshViaEngine? {
        stateLock.lock()
        defer { stateLock.unlock() }
        return engineStorage
    }

    private func setEngine(_ engine: MeshViaEngine?) {
        stateLock.lock()
        engineStorage = engine
        stateLock.unlock()
    }

    private var isStopping: Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return stoppingStorage
    }

    private func setStopping(_ stopping: Bool) {
        stateLock.lock()
        stoppingStorage = stopping
        stateLock.unlock()
    }

    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        guard let protocolConfig = protocolConfiguration as? NETunnelProviderProtocol,
              let json = protocolConfig.providerConfiguration?[ControlProtocol.engineConfigKey] as? String,
              let data = json.data(using: .utf8),
              let config = try? WireJSON.decode(EngineConfig.self, from: data)
        else {
            completionHandler(WireError(code: 2001, context: "missing or invalid engine_config"))
            return
        }
        guard config.splitTunnel else {
            completionHandler(WireError(code: 2001, context: "P0 only supports split tunnel"))
            return
        }
        guard let settings = NetworkSettingsBuilder.build(config) else {
            completionHandler(WireError(code: 2006, context: "no usable tunnel address"))
            return
        }
        setTunnelNetworkSettings(settings) { [weak self] error in
            guard let self else { return }
            if let error {
                completionHandler(error)
                return
            }
            self.engineQueue.async {
                do {
                    let engine = try MeshViaEngine(config: config)
                    try engine.start()
                    self.setEngine(engine)
                    self.setStopping(false)
                    self.startPumps(engine: engine)
                    completionHandler(nil)
                } catch {
                    self.setTunnelNetworkSettings(nil) { _ in }
                    completionHandler(error)
                }
            }
        }
    }

    override func stopTunnel(
        with reason: NEProviderStopReason,
        completionHandler: @escaping () -> Void
    ) {
        setStopping(true)
        engineQueue.async {
            self.outboundTimer?.cancel()
            self.outboundTimer = nil
            self.eventTimer?.cancel()
            self.eventTimer = nil
            self.pathMonitor?.cancel()
            self.pathMonitor = nil
            let engine = self.currentEngine()
            self.setEngine(nil)
            try? engine?.stop()
            self.setTunnelNetworkSettings(nil) { _ in
                completionHandler()
            }
        }
    }

    override func sleep(completionHandler: @escaping () -> Void) {
        _ = currentEngine()?.pushNetworkChange(kind: NetworkChangeCode.sleep, interfaceCount: 0)
        completionHandler()
    }

    override func wake() {
        _ = currentEngine()?.pushNetworkChange(kind: NetworkChangeCode.wake, interfaceCount: 0)
    }

    override func handleAppMessage(
        _ messageData: Data,
        completionHandler: ((Data?) -> Void)?
    ) {
        guard let completionHandler,
              let message = try? WireJSON.decode(ProviderMessage.self, from: messageData)
        else {
            completionHandler?(nil)
            return
        }
        switch message.command {
        case .snapshot:
            completionHandler(currentEngine()?.snapshotData())
        case .selftest:
            guard let engine = currentEngine(), let family = message.family else {
                completionHandler(nil)
                return
            }
            let timeoutMs = message.timeoutMs ?? 5_000
            selftestQueue.async {
                do {
                    let report = try engine.runSelfTest(family: family, timeoutMs: timeoutMs)
                    completionHandler(try WireJSON.encode(report))
                } catch {
                    self.logger.error(
                        "selftest failed: \(String(describing: error), privacy: .public)"
                    )
                    completionHandler(nil)
                }
            }
        }
    }

    private func startPumps(engine: MeshViaEngine) {
        readPackets(engine: engine)

        let outbound = DispatchSource.makeTimerSource(queue: pumpQueue)
        outbound.schedule(deadline: .now(), repeating: .milliseconds(20))
        outbound.setEventHandler { [weak self] in
            guard let self, let engine = self.currentEngine() else { return }
            self.drainOutbound(engine: engine)
        }
        outbound.resume()
        outboundTimer = outbound

        let events = DispatchSource.makeTimerSource(queue: engineQueue)
        events.schedule(deadline: .now() + .milliseconds(250), repeating: .milliseconds(250))
        events.setEventHandler { [weak self] in
            guard let self, let engine = self.currentEngine() else { return }
            while let data = engine.nextEventData() {
                if let line = String(data: data, encoding: .utf8) {
                    self.logger.info("engine event \(line, privacy: .public)")
                }
            }
        }
        events.resume()
        eventTimer = events

        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { path in
            let code = path.status == .satisfied
                ? NetworkChangeCode.pathSatisfied
                : NetworkChangeCode.pathUnsatisfied
            _ = engine.pushNetworkChange(
                kind: code,
                interfaceCount: UInt32(path.availableInterfaces.count)
            )
        }
        monitor.start(queue: pumpQueue)
        pathMonitor = monitor
    }

    private func readPackets(engine: MeshViaEngine) {
        guard !isStopping else { return }
        packetFlow.readPackets { [weak self] packets, _ in
            guard let self, !self.isStopping else { return }
            for packet in packets {
                let code = engine.pushInbound(packet)
                if code != MESHVIA_FFI_OK {
                    self.logger.error("push_inbound rc=\(code, privacy: .public)")
                }
            }
            self.readPackets(engine: engine)
        }
    }

    private func drainOutbound(engine: MeshViaEngine) {
        guard !isStopping else { return }
        for _ in 0..<64 {
            let length = engine.drainOutbound(into: &outboundBuffer)
            if length == 0 {
                return
            }
            if length < 0 {
                if length != MESHVIA_FFI_ERR_BUFFER {
                    logger.error("drain_outbound rc=\(length, privacy: .public)")
                }
                return
            }
            let packet = Data(outboundBuffer.prefix(Int(length)))
            guard let family = Self.addressFamily(of: packet) else {
                logger.error("outbound packet has an unknown IP version")
                continue
            }
            let accepted = packetFlow.writePackets(
                [packet],
                withProtocols: [NSNumber(value: family)]
            )
            if !accepted {
                logger.error("packetFlow rejected an outbound packet")
            }
        }
    }

    private static func addressFamily(of packet: Data) -> Int32? {
        guard let first = packet.first else { return nil }
        switch first >> 4 {
        case 4: return Int32(AF_INET)
        case 6: return Int32(AF_INET6)
        default: return nil
        }
    }
}

enum NetworkSettingsBuilder {
    static func build(_ config: EngineConfig) -> NEPacketTunnelNetworkSettings? {
        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "127.0.0.1")
        settings.mtu = NSNumber(value: config.mtu)

        let ipv4Addresses = config.addresses.filter { isIPv4($0.address) }
        let ipv6Addresses = config.addresses.filter { !isIPv4($0.address) }

        if !ipv4Addresses.isEmpty {
            let ipv4 = NEIPv4Settings(
                addresses: ipv4Addresses.map(\.address),
                subnetMasks: ipv4Addresses.map { ipv4Mask(prefix: Int($0.prefixLen)) }
            )
            ipv4.includedRoutes = config.routes.filter { isIPv4($0.destination) }.map { route in
                NEIPv4Route(
                    destinationAddress: ipv4NetworkAddress(route.destination),
                    subnetMask: ipv4Mask(prefix: Int(route.prefixLen))
                )
            }
            settings.ipv4Settings = ipv4
        }

        if !ipv6Addresses.isEmpty {
            let ipv6 = NEIPv6Settings(
                addresses: ipv6Addresses.map(\.address),
                networkPrefixLengths: ipv6Addresses.map { NSNumber(value: $0.prefixLen) }
            )
            ipv6.includedRoutes = config.routes.filter { !isIPv4($0.destination) }.map { route in
                NEIPv6Route(
                    destinationAddress: route.destination,
                    networkPrefixLength: NSNumber(value: route.prefixLen)
                )
            }
            settings.ipv6Settings = ipv6
        }

        if ipv4Addresses.isEmpty && ipv6Addresses.isEmpty {
            return nil
        }
        if !config.dnsServers.isEmpty {
            settings.dnsSettings = NEDNSSettings(servers: config.dnsServers)
        }
        return settings
    }

    private static func isIPv4(_ address: String) -> Bool {
        address.contains(":") == false
    }

    private static func ipv4Mask(prefix: Int) -> String {
        let clamped = max(0, min(32, prefix))
        let mask: UInt32 = clamped == 0 ? 0 : UInt32.max << (32 - clamped)
        return [
            String((mask >> 24) & 0xff),
            String((mask >> 16) & 0xff),
            String((mask >> 8) & 0xff),
            String(mask & 0xff),
        ].joined(separator: ".")
    }

    private static func ipv4NetworkAddress(_ address: String) -> String {
        let octets = address.split(separator: ".").compactMap { UInt8($0) }
        guard octets.count == 4 else { return address }
        // The route supplied by the Tauri client is already a network address;
        // preserve it rather than re-deriving without a prefix.
        return octets.map(String.init).joined(separator: ".")
    }
}
